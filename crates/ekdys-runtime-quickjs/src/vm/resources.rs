use ekdys_runtime::ResourceBundle;
use rquickjs::{Ctx, Exception, Function, Object, TypedArray, Value, function::Opt};
use std::rc::Rc;

fn byte_count(options: &Object<'_>, key: &str) -> rquickjs::Result<Option<usize>> {
    let value: Value = options.get(key)?;
    if value.is_undefined() {
        return Ok(None);
    }
    let limit = ekdys_core::MAX_SAFE_INTEGER.min(usize::MAX as u64) as f64;
    value
        .as_number()
        .filter(|n| (0.0..=limit).contains(n) && n.fract() == 0.0)
        .map(|n| Some(n as usize))
        .ok_or_else(|| Exception::throw_range(options.ctx(), "Invalid resource range"))
}

fn load<'js>(
    ctx: Ctx<'js>,
    bundle: &ResourceBundle,
    name: &str,
    options: Opt<Value<'js>>,
) -> rquickjs::Result<Value<'js>> {
    let (text, offset, length) = match options.0.filter(|v| !v.is_undefined()) {
        None => (false, 0, None),
        Some(value) => {
            let options = value
                .as_object()
                .filter(|_| !value.is_array() && !value.is_function())
                .ok_or_else(|| Exception::throw_type(&ctx, "Invalid resource options"))?;
            let format: Value = options.get("type")?;
            let text = if format.is_undefined() {
                false
            } else {
                match format.get::<String>()?.as_str() {
                    "bytes" => false,
                    "text" => true,
                    _ => return Err(Exception::throw_type(&ctx, "Invalid resource format")),
                }
            };
            (
                text,
                byte_count(options, "offset")?.unwrap_or(0),
                byte_count(options, "length")?,
            )
        }
    };
    let Some(data) = bundle
        .load(name, offset, length)
        .map_err(|message| Exception::throw_range(&ctx, message))?
    else {
        return Ok(Value::new_null(ctx));
    };
    if text {
        let text = std::str::from_utf8(&data)
            .map_err(|_| Exception::throw_type(&ctx, "Resource is not UTF-8"))?;
        Ok(rquickjs::String::from_str(ctx, text)?.into_value())
    } else {
        // Copy into the VM allocator so retained arrays count against its heap.
        Ok(TypedArray::<u8>::new_copy(ctx, &data)?.into_value())
    }
}

pub(super) fn install<'js>(bundle: ResourceBundle, ctx: &Ctx<'js>) -> rquickjs::Result<()> {
    let bundle = Rc::new(bundle);
    let sizes = Rc::clone(&bundle);
    let api = Object::new(ctx.clone())?;
    api.set(
        "size",
        Function::new(ctx.clone(), move |name: String| {
            sizes.size(&name).map(|size| size as f64)
        })?,
    )?;
    api.set(
        "load",
        Function::new(
            ctx.clone(),
            move |ctx: Ctx<'js>, name: String, options: Opt<Value<'js>>| {
                load(ctx, &bundle, &name, options)
            },
        )?,
    )?;
    ctx.globals().set("__ekdysResources", api)
}
