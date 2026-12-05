use ekdys_runtime::ResourceBundle;
use rquickjs::{Ctx, Function, Object, TypedArray, Value};
use std::sync::Arc;

pub(super) fn install<'js>(bundle: ResourceBundle, ctx: &Ctx<'js>) -> rquickjs::Result<()> {
    let bundle = Arc::new(bundle);
    let bytes = Arc::clone(&bundle);
    let api = Object::new(ctx.clone())?;
    api.set(
        "readBytes",
        Function::new(
            ctx.clone(),
            move |ctx: Ctx<'js>, name: rquickjs::String<'js>| -> rquickjs::Result<Value<'js>> {
                let name = name.to_string()?;
                match bytes.get(&name) {
                    Some(data) => Ok(TypedArray::<u8>::new_copy(ctx, data)?.into_value()),
                    None => Ok(Value::new_null(ctx)),
                }
            },
        )?,
    )?;
    api.set(
        "readText",
        Function::new(
            ctx.clone(),
            move |ctx: Ctx<'js>, name: rquickjs::String<'js>| -> rquickjs::Result<Value<'js>> {
                let name = name.to_string()?;
                match bundle.get(&name) {
                    Some(data) => {
                        let text = std::str::from_utf8(data).map_err(|_| {
                            rquickjs::Exception::throw_type(&ctx, "Resource is not UTF-8")
                        })?;
                        Ok(rquickjs::String::from_str(ctx, text)?.into_value())
                    }
                    None => Ok(Value::new_null(ctx)),
                }
            },
        )?,
    )?;
    ctx.globals().set("__ekdysResources", api)
}
