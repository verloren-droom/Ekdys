//! One approved HTTPS operation over an anonymous host channel.
use super::channel::Channel;
use ekdys_core::{
    MAX_HTTPS_ARGUMENT_BYTES, MAX_JSON_BYTES, parse_json, valid_display_text, valid_display_title,
};
use ekdys_peer::{https, tcp::first_public_ipv4};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::{
    collections::BTreeMap,
    fmt::Write,
    net::{Ipv4Addr, ToSocketAddrs},
    sync::{Arc, mpsc},
    thread,
    time::{Duration, Instant},
};
use zeroize::{Zeroize, Zeroizing};

const MAX_CONTROL_BYTES: usize = 8192;
const MAX_KEY_BYTES: usize = 1024;
const MAX_RETURN_BYTES: usize = 4096;
const MAX_EXCERPT_BYTES: usize = 8192;
const MAX_TIMEOUT: Duration = Duration::from_secs(45);
const INVALID: &str = "https_request_invalid";
const INVALID_RESPONSE: &str = "https_response_invalid";
const OVERSIZED_RESPONSE: &str = "https_response_too_large";

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Control {
    argument: String,
    #[serde(default, deserialize_with = "present")]
    value: Option<String>,
    #[serde(default, deserialize_with = "present")]
    excerpt: Option<bool>,
    timeout_ms: u64,
}

impl Drop for Control {
    fn drop(&mut self) {
        self.argument.zeroize();
        self.value.zeroize();
    }
}

#[derive(Clone, Copy, PartialEq, Eq, serde::Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Mode {
    Configure,
    Read,
    Select,
    Send,
}

impl Mode {
    fn is_get(self) -> bool {
        matches!(self, Self::Configure | Self::Read)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Plan {
    mode: Mode,
    scope: String,
    recipient: String,
    binding: String,
    label: String,
    authentication: String,
    #[serde(default)]
    headers: BTreeMap<String, String>,
    #[serde(default, deserialize_with = "present")]
    body: Option<Map<String, Value>>,
    #[serde(default, deserialize_with = "present")]
    response: Option<Vec<String>>,
}

fn present<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    T::deserialize(deserializer).map(Some)
}

fn decode<T: serde::de::DeserializeOwned>(bytes: &[u8]) -> Result<T, &'static str> {
    let source = std::str::from_utf8(bytes).map_err(|_| INVALID)?;
    let value = parse_json(source).map_err(|_| INVALID)?;
    serde_json::from_value(value).map_err(|_| INVALID)
}

struct Budget(Instant);
impl https::Control for Budget {
    fn deadline(&self) -> Instant {
        self.0
    }

    fn check(&self) -> Result<(), &'static str> {
        if Instant::now() >= self.0 {
            Err("https_deadline_exceeded")
        } else {
            Ok(())
        }
    }
}

struct Endpoint<'a> {
    host: &'a str,
    authority: &'a str,
    port: u16,
    path: &'a str,
}

impl<'a> Endpoint<'a> {
    fn parse(recipient: &'a str) -> Result<Self, &'static str> {
        if recipient.len() > 512 {
            return Err(INVALID);
        }
        let location = recipient.strip_prefix("https://").ok_or(INVALID)?;
        let (authority, path) = location.split_at(location.find('/').ok_or(INVALID)?);
        let (host, authority, port) = match authority.split_once(':') {
            Some((host, digits)) => {
                let port = digits.parse::<u16>().map_err(|_| INVALID)?;
                if port == 0 || digits != port.to_string() {
                    return Err(INVALID);
                }
                (host, if port == 443 { host } else { authority }, port)
            }
            None => (authority, authority, 443),
        };
        if !host.contains('.')
            || host.len() > 253
            || host.split('.').any(|part| {
                part.is_empty()
                    || part.len() > 63
                    || part.starts_with('-')
                    || part.ends_with('-')
                    || !part.bytes().all(|byte| {
                        byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-'
                    })
            })
            || !valid_path(path)
        {
            return Err(INVALID);
        }
        Ok(Self {
            host,
            authority,
            port,
            path,
        })
    }

    fn recipient(&self) -> String {
        format!("https://{}{}", self.authority, self.path)
    }
}

fn valid_path(path: &str) -> bool {
    path.starts_with('/')
        && !path.contains("//")
        && !path.split('/').any(|segment| matches!(segment, "." | ".."))
        && path
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"/:._~-".contains(&byte))
}

fn valid_binding(path: &str) -> bool {
    path.len() <= 512 && valid_path(&path.replacen("{object}", "name", 1))
}

fn valid_object(label: &str) -> bool {
    label.len() <= 96
        && label
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_alphanumeric)
        && label
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
}

fn header_name(name: &str) -> bool {
    (2..=64).contains(&name.len())
        && name.as_bytes()[0].is_ascii_lowercase()
        && !name.ends_with('-')
        && name
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
}

impl Plan {
    fn validate(&self, control: &Control) -> Result<(), &'static str> {
        let endpoint = Endpoint::parse(&self.recipient)?;
        if !valid_display_text(&self.scope, 96)
            || !valid_display_title(&self.label)
            || !valid_binding(&self.binding)
            || !(self.authentication == "bearer"
                || (self.authentication.starts_with("x-") && header_name(&self.authentication)))
            || self.headers.len() > 4
            || self.headers.iter().any(|(name, value)| {
                !header_name(name)
                    || !name.ends_with("-version")
                    || name == &self.authentication
                    || value.is_empty()
                    || value.len() > 128
                    || !value.bytes().all(|byte| (b' '..=b'~').contains(&byte))
            })
            || control.excerpt == Some(false)
        {
            return Err(INVALID);
        }
        if !self.mode.is_get()
            && (!valid_object(&self.label)
                || endpoint.path != self.binding.replacen("{object}", &self.label, 1))
        {
            return Err(INVALID);
        }
        let send = self.mode == Mode::Send;
        if send != control.value.is_some()
            || send != self.body.is_some()
            || (!send && control.excerpt.is_some())
            || control
                .value
                .as_deref()
                .is_some_and(|value| !valid_display_text(value, ekdys_core::MAX_PLUGIN_INPUT_BYTES))
            || ((self.mode != Mode::Select) != self.response.is_some())
            || (self.mode == Mode::Select && !self.headers.is_empty())
        {
            return Err(INVALID);
        }
        Ok(())
    }

    fn preview(&self, recipient: &str) -> Value {
        let mut preview = json!({
            "mode": self.mode,
            "scope": self.scope,
            "recipient": recipient,
            "binding": self.binding,
            "label": self.label,
            "authentication": self.authentication,
        });
        match self.mode {
            Mode::Configure => preview["credentialCheck"] = true.into(),
            Mode::Select | Mode::Send => preview["excerpts"] = true.into(),
            Mode::Read => {}
        }
        preview
    }
}

fn read_exact(channel: &Channel, bytes: &mut [u8], deadline: Instant) -> Result<(), &'static str> {
    if !channel.read(bytes, Some(deadline))? {
        return Err("gui_frame_truncated");
    }
    Ok(())
}

fn read_frame(
    channel: &Channel,
    max: usize,
    deadline: Instant,
) -> Result<Zeroizing<Vec<u8>>, &'static str> {
    let mut prefix = [0; 4];
    read_exact(channel, &mut prefix, deadline)?;
    let bytes = u32::from_be_bytes(prefix) as usize;
    if !(1..=max).contains(&bytes) {
        return Err("gui_frame_too_large");
    }
    let mut data = Zeroizing::new(vec![0; bytes]);
    read_exact(channel, &mut data, deadline)?;
    Ok(data)
}

fn append_excerpt(prompt: &mut String, first: u32, data: &[u8]) -> Result<(), &'static str> {
    let text = std::str::from_utf8(data).map_err(|_| INVALID)?;
    let lines = text.split('\n').count();
    if first == 0
        || lines > 100
        || u64::from(first) + lines as u64 - 1 > 1_048_577
        || text.trim().is_empty()
        || text
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\t' | '\n'))
    {
        return Err(INVALID);
    }
    writeln!(
        prompt,
        "\n\nSelected file excerpt (starting at line {first}):"
    )
    .map_err(|_| INVALID)?;
    prompt.push_str(text);
    Ok(())
}

fn find_input(value: &mut Value) -> Result<Option<&mut Value>, &'static str> {
    if let Some(fields) = value.as_object()
        && fields.contains_key("$input")
    {
        return if fields.len() == 1 && fields["$input"] == true {
            Ok(Some(value))
        } else {
            Err(INVALID)
        };
    }
    match value {
        Value::Array(values) => find_in_children(values.iter_mut()),
        Value::Object(fields) => find_in_children(fields.values_mut()),
        _ => Ok(None),
    }
}

fn find_in_children<'a>(
    children: impl Iterator<Item = &'a mut Value>,
) -> Result<Option<&'a mut Value>, &'static str> {
    let mut input = None;
    for child in children {
        if let Some(value) = find_input(child)?
            && input.replace(value).is_some()
        {
            return Err(INVALID);
        }
    }
    Ok(input)
}

const MAX_ROWS: usize = 32;

#[derive(Default)]
enum Projection {
    #[default]
    Scalar,
    Fields(BTreeMap<String, Projection>),
}

impl Projection {
    fn parse(paths: &[String]) -> Result<Self, &'static str> {
        if paths.is_empty() || paths.len() > 24 {
            return Err(INVALID);
        }
        let mut result = Self::Fields(BTreeMap::new());
        for path in paths {
            let path = path.strip_prefix('/').ok_or(INVALID)?;
            if path.len() > 127 {
                return Err(INVALID);
            }
            let segments: Vec<_> = path.split('/').collect();
            if segments.len() > 10
                || segments.iter().any(|segment| {
                    segment.is_empty()
                        || (*segment != "*"
                            && !segment
                                .bytes()
                                .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte)))
                })
            {
                return Err(INVALID);
            }
            result.add(&segments)?;
        }
        Ok(result)
    }

    fn add(&mut self, segments: &[&str]) -> Result<(), &'static str> {
        let Self::Fields(children) = self else {
            return Err(INVALID);
        };
        let (name, rest) = segments.split_first().ok_or(INVALID)?;
        if children
            .keys()
            .any(|existing| (existing == "*") != (*name == "*"))
        {
            return Err(INVALID);
        }
        if rest.is_empty() {
            if children.insert((*name).into(), Self::Scalar).is_some() {
                return Err(INVALID);
            }
        } else {
            children
                .entry((*name).into())
                .or_insert_with(|| Self::Fields(BTreeMap::new()))
                .add(rest)?;
        }
        Ok(())
    }

    fn collect(&self, value: &Value, rows: usize, truncated: &mut bool) -> Option<Value> {
        let Self::Fields(fields) = self else {
            return (!value.is_object() && !value.is_array()).then(|| value.clone());
        };
        if let Some(child) = fields.get("*") {
            let list = value.as_array()?;
            *truncated |= list.len() > rows;
            return Some(Value::Array(
                list.iter()
                    .take(rows)
                    .map(|item| child.collect(item, rows, truncated).unwrap_or(Value::Null))
                    .collect(),
            ));
        }
        match value {
            Value::Object(value) => Some(Value::Object(
                fields
                    .iter()
                    .filter_map(|(name, child)| {
                        let found = child.collect(value.get(name)?, rows, truncated)?;
                        Some((name.clone(), found))
                    })
                    .collect(),
            )),
            Value::Array(value) => {
                let mut selected = Vec::new();
                for (name, child) in fields {
                    let Some(index) = name
                        .parse::<usize>()
                        .ok()
                        .filter(|index| *index < MAX_ROWS && name == &index.to_string())
                    else {
                        continue;
                    };
                    if let Some(found) = value
                        .get(index)
                        .and_then(|item| child.collect(item, rows, truncated))
                    {
                        if index >= selected.len() {
                            selected.resize(index + 1, Value::Null);
                        }
                        selected[index] = found;
                    }
                }
                Some(Value::Array(selected))
            }
            _ => None,
        }
    }
}

fn contains_key(value: &Value, key: &str) -> bool {
    match value {
        Value::String(text) => text.contains(key),
        Value::Array(items) => items.iter().any(|item| contains_key(item, key)),
        Value::Object(items) => items
            .iter()
            .any(|(name, item)| name.contains(key) || contains_key(item, key)),
        _ => false,
    }
}

fn project(
    raw: &[u8],
    projection: &Projection,
    key: &str,
    mode: Mode,
) -> Result<String, &'static str> {
    let input = std::str::from_utf8(raw).map_err(|_| INVALID_RESPONSE)?;
    let value = PrivateJson(parse_json(input).map_err(|_| INVALID_RESPONSE)?);
    if !value.0.is_object() {
        return Err(INVALID_RESPONSE);
    }
    if input.contains(key) || contains_key(&value.0, key) {
        return Err("https_response_private");
    }
    let mut limit = MAX_ROWS;
    loop {
        let mut truncated = false;
        let body = projection
            .collect(&value.0, limit, &mut truncated)
            .ok_or(INVALID_RESPONSE)?;
        if body.as_object().is_some_and(Map::is_empty) {
            return Err(INVALID_RESPONSE);
        }
        let text = json!({"body": body, "truncated": truncated}).to_string();
        if text.len() <= MAX_RETURN_BYTES {
            return Ok(text);
        }
        if !mode.is_get() || limit == 1 {
            return Err(OVERSIZED_RESPONSE);
        }
        limit /= 2;
    }
}

fn resolve(endpoint: &Endpoint<'_>, budget: &Budget) -> Result<Ipv4Addr, &'static str> {
    use https::Control as _;
    budget.check()?;
    let host = endpoint.host.to_owned();
    let port = endpoint.port;
    let (sender, receiver) = mpsc::sync_channel(1);
    // Blocking system DNS is isolated to the disposable request process.
    thread::Builder::new()
        .name("https-dns".into())
        .spawn(move || {
            let address = (host.as_str(), port)
                .to_socket_addrs()
                .map_err(|_| "https_dns_failed")
                .and_then(|addresses| {
                    first_public_ipv4(addresses).ok_or("https_public_address_required")
                });
            let _ = sender.send(address);
        })
        .map_err(|_| "https_dns_failed")?;
    let address = receiver
        .recv_timeout(budget.deadline().saturating_duration_since(Instant::now()))
        .map_err(|_| "https_dns_timeout")??;
    budget.check()?;
    Ok(address)
}

fn request_status(code: u16) -> Result<(), &'static str> {
    match code {
        200..=299 => Ok(()),
        300..=399 => Err("https_redirect_refused"),
        401 | 403 => Err("https_access_rejected"),
        429 => Err("https_rate_limited"),
        400..=499 => Err("https_request_rejected"),
        _ => Err("https_service_unavailable"),
    }
}

fn execute(
    endpoint: &Endpoint<'_>,
    plan: &Plan,
    request_body: Option<&[u8]>,
    projection: &Projection,
    key: &str,
    budget: &Budget,
) -> Result<String, &'static str> {
    let address = resolve(endpoint, budget)?;
    let roots = rustls::RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    let tls = https::configuration_with_roots(roots, None)?;
    let bearer = (plan.authentication == "bearer").then(|| Zeroizing::new(format!("Bearer {key}")));
    let authorization = if let Some(bearer) = &bearer {
        ("authorization", bearer.as_str())
    } else {
        (plan.authentication.as_str(), key)
    };
    let headers: Vec<_> = std::iter::once(authorization)
        .chain(
            plan.headers
                .iter()
                .map(|(name, value)| (name.as_str(), value.as_str())),
        )
        .collect();
    let request = https::Request {
        host: endpoint.host,
        authority: endpoint.authority,
        address,
        port: endpoint.port,
        path: endpoint.path,
        max: if request_body.is_some() {
            32768
        } else {
            MAX_JSON_BYTES
        },
        expected: None,
    };
    let raw = request_json(request, &headers, request_body, &tls, budget)?;
    project(&raw, projection, key, plan.mode)
}

fn request_json(
    request: https::Request<'_>,
    headers: &[(&str, &str)],
    body: Option<&[u8]>,
    tls: &Arc<rustls::ClientConfig>,
    budget: &Budget,
) -> Result<Zeroizing<Vec<u8>>, &'static str> {
    match body {
        Some(body) => https::post_json(request, headers, body, tls, budget, request_status)
            .map_err(|error| {
                if error == "https_service_unavailable" {
                    "https_delivery_unknown"
                } else {
                    error
                }
            }),
        None => https::get_json(request, headers, tls, budget, request_status).map_err(|error| {
            match error {
                "https_download_too_large" => OVERSIZED_RESPONSE,
                "https_http_invalid" | "https_encoding_rejected" => INVALID_RESPONSE,
                error => error,
            }
        }),
    }
    .map(Zeroizing::new)
}

pub fn run() -> Result<(), &'static str> {
    use https::Control as _;
    let started = Instant::now();
    let channel = Channel::stdio()?;
    let mut control: Control = decode(&read_frame(
        &channel,
        MAX_CONTROL_BYTES,
        started + MAX_TIMEOUT,
    )?)?;
    let timeout = Duration::from_millis(control.timeout_ms);
    if timeout.is_zero()
        || timeout > MAX_TIMEOUT
        || control.argument.len() > MAX_HTTPS_ARGUMENT_BYTES
    {
        return Err(INVALID);
    }
    let budget = Budget(started + timeout);
    let mut plan: Plan = decode(control.argument.as_bytes())?;
    plan.validate(&control)?;
    let mut body = plan
        .body
        .take()
        .map(|body| PrivateJson(Value::Object(body)));
    let input = match body.as_mut() {
        Some(content) => Some(find_input(&mut content.0)?.ok_or(INVALID)?),
        None => None,
    };
    let projection = plan
        .response
        .as_deref()
        .map(Projection::parse)
        .transpose()?;
    let endpoint = Endpoint::parse(&plan.recipient)?;
    budget.check()?;
    channel.send(&plan.preview(&endpoint.recipient()), budget.deadline())?;
    if plan.mode == Mode::Select {
        return Ok(());
    }

    let key = read_frame(&channel, MAX_KEY_BYTES, budget.deadline())?;
    if !key.iter().all(u8::is_ascii_graphic) {
        return Err(INVALID);
    }
    let key = std::str::from_utf8(&key).map_err(|_| INVALID)?;
    let mut prompt = control.value.take().map(Zeroizing::new);
    if control.excerpt == Some(true) {
        let mut first = [0; 4];
        read_exact(&channel, &mut first, budget.deadline())?;
        let source = read_frame(&channel, MAX_EXCERPT_BYTES, budget.deadline())?;
        append_excerpt(
            prompt.as_mut().ok_or(INVALID)?,
            u32::from_be_bytes(first),
            &source,
        )?;
    }
    if channel.read(&mut [0], Some(budget.deadline()))? {
        return Err(INVALID);
    }
    if let (Some(slot), Some(prompt)) = (input, &mut prompt) {
        *slot = Value::String(std::mem::take(&mut **prompt));
    }
    let request_body = body
        .as_ref()
        .map(|body| serde_json::to_vec(&body.0))
        .transpose()
        .map_err(|_| INVALID)?
        .map(Zeroizing::new);
    drop(body);
    let result = execute(
        &endpoint,
        &plan,
        request_body.as_ref().map(|body| body.as_slice()),
        projection.as_ref().ok_or(INVALID)?,
        key,
        &budget,
    );
    let response = match result {
        Ok(text) => json!({"status": "ok", "text": text}),
        Err("https_delivery_unknown") => json!({"status": "unknown"}),
        Err(code) => json!({"status": "failed", "code": code}),
    };
    channel.send(&response, budget.deadline())
}

struct PrivateJson(Value);

impl Drop for PrivateJson {
    fn drop(&mut self) {
        clear_json(&mut self.0);
    }
}

fn clear_json(value: &mut Value) {
    match value {
        Value::String(text) => text.zeroize(),
        Value::Array(values) => values.iter_mut().for_each(clear_json),
        Value::Object(fields) => {
            for (mut key, mut value) in std::mem::take(fields) {
                key.zeroize();
                clear_json(&mut value);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests;
