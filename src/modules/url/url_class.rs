//! `URL` class and WHATWG-style parsing helpers.

use std::rc::Rc;

use crate::object::{ObjRef, PropKey};

use crate::runtime::Realm;
use crate::value::{JsResult, JsValue};

use crate::modules::shared;
use crate::modules::shared::text;
use super::search_params;

#[derive(Clone)]
pub(crate) struct UrlState {
    pub protocol: String,
    pub username: String,
    pub password: String,
    pub hostname: String,
    pub port: String,
    pub pathname: String,
    pub search: String,
    pub hash: String,
    pub has_authority: bool,
}

impl UrlState {
    fn new() -> Self {
        Self {
            protocol: String::new(),
            username: String::new(),
            password: String::new(),
            hostname: String::new(),
            port: String::new(),
            pathname: String::new(),
            search: String::new(),
            hash: String::new(),
            has_authority: false,
        }
    }

    fn scheme(&self) -> &str {
        self.protocol.trim_end_matches(':')
    }

    fn origin(&self) -> String {
        match self.scheme() {
            "http" | "https" | "ws" | "wss" | "ftp" => {
                let mut origin = format!("{}//{}", self.protocol, self.hostname);
                if !self.port.is_empty() {
                    origin.push(':');
                    origin.push_str(&self.port);
                }
                origin
            }
            "file" => "null".into(),
            _ if self.has_authority && !self.hostname.is_empty() => {
                let mut origin = format!("{}//{}", self.protocol, self.hostname);
                if !self.port.is_empty() {
                    origin.push(':');
                    origin.push_str(&self.port);
                }
                origin
            }
            _ => "null".into(),
        }
    }

    fn host(&self) -> String {
        if self.port.is_empty() {
            self.hostname.clone()
        } else {
            format!("{}:{}", self.hostname, self.port)
        }
    }

    fn href(&self) -> String {
        let mut out = String::new();
        out.push_str(&self.protocol);
        if self.has_authority || matches!(self.scheme(), "http" | "https" | "ws" | "wss" | "ftp" | "file") {
            out.push_str("//");
            if !self.username.is_empty() {
                out.push_str(&self.username);
                if !self.password.is_empty() {
                    out.push(':');
                    out.push_str(&self.password);
                }
                out.push('@');
            }
            out.push_str(&self.hostname);
            if !self.port.is_empty() {
                out.push(':');
                out.push_str(&self.port);
            }
        }
        out.push_str(&self.pathname);
        out.push_str(&self.search);
        out.push_str(&self.hash);
        out
    }
}

const FIELDS: [&str; 9] = [
    "url_protocol",
    "url_username",
    "url_password",
    "url_hostname",
    "url_port",
    "url_pathname",
    "url_search",
    "url_hash",
    "url_has_authority",
];

pub(crate) fn read_state(object: &ObjRef) -> Option<UrlState> {
    let protocol = shared::get_hidden_string(object, FIELDS[0])?;
    Some(UrlState {
        protocol,
        username: shared::get_hidden_string(object, FIELDS[1]).unwrap_or_default(),
        password: shared::get_hidden_string(object, FIELDS[2]).unwrap_or_default(),
        hostname: shared::get_hidden_string(object, FIELDS[3]).unwrap_or_default(),
        port: shared::get_hidden_string(object, FIELDS[4]).unwrap_or_default(),
        pathname: shared::get_hidden_string(object, FIELDS[5]).unwrap_or_default(),
        search: shared::get_hidden_string(object, FIELDS[6]).unwrap_or_default(),
        hash: shared::get_hidden_string(object, FIELDS[7]).unwrap_or_default(),
        has_authority: shared::get_hidden_bool(object, FIELDS[8]),
    })
}

fn write_state(object: &ObjRef, state: &UrlState) {
    shared::set_hidden(object, FIELDS[0], JsValue::string(state.protocol.clone()));
    shared::set_hidden(object, FIELDS[1], JsValue::string(state.username.clone()));
    shared::set_hidden(object, FIELDS[2], JsValue::string(state.password.clone()));
    shared::set_hidden(object, FIELDS[3], JsValue::string(state.hostname.clone()));
    shared::set_hidden(object, FIELDS[4], JsValue::string(state.port.clone()));
    shared::set_hidden(object, FIELDS[5], JsValue::string(state.pathname.clone()));
    shared::set_hidden(object, FIELDS[6], JsValue::string(state.search.clone()));
    shared::set_hidden(object, FIELDS[7], JsValue::string(state.hash.clone()));
    shared::set_hidden(object, FIELDS[8], JsValue::Bool(state.has_authority));
}

pub(crate) fn set_url_search(_realm: &mut Realm, object: &ObjRef, search: String) {
    shared::set_hidden(object, FIELDS[6], JsValue::string(search));
}

fn class_prototype(realm: &Realm) -> Option<ObjRef> {
    let constructor = realm.global_get("URL");
    let object = constructor.as_object()?;
    match object.get("prototype") {
        JsValue::Object(prototype) => Some(prototype),
        _ => None,
    }
}

fn is_special_scheme(scheme: &str) -> bool {
    matches!(scheme, "http" | "https" | "ftp" | "ws" | "wss" | "file")
}

fn default_port(scheme: &str) -> Option<u32> {
    match scheme {
        "http" | "ws" => Some(80),
        "https" | "wss" => Some(443),
        "ftp" => Some(21),
        _ => None,
    }
}

fn adapt_bias(mut delta: u32, points: u32, first_time: bool) -> u32 {
    delta = if first_time { delta / 700 } else { delta / 2 };
    delta += delta / points;
    let mut k = 0;
    while delta > ((36 - 1) * 26) / 2 {
        delta /= 35;
        k += 36;
    }
    k + (36 * delta) / (delta + 38)
}

fn punycode_encode(input: &str) -> Option<String> {
    const BASE: u32 = 36;
    const TMIN: u32 = 1;
    const TMAX: u32 = 26;
    let chars: Vec<u32> = input.chars().map(|ch| ch as u32).collect();
    let mut output = String::new();
    let mut basic = 0usize;
    for ch in input.chars() {
        if ch.is_ascii() {
            output.push(ch.to_ascii_lowercase());
            basic += 1;
        }
    }
    if basic > 0 {
        output.push('-');
    }
    let mut handled = basic;
    let mut n = 128u32;
    let mut delta = 0u32;
    let mut bias = 72u32;
    while handled < chars.len() {
        let m = chars
            .iter()
            .copied()
            .filter(|&c| c >= n)
            .min()
            .unwrap_or(n);
        delta = delta.checked_add((m - n).checked_mul((handled + 1) as u32)?)?;
        n = m;
        for &c in &chars {
            if c < n {
                delta = delta.checked_add(1)?;
            } else if c == n {
                let mut q = delta;
                let mut k = BASE;
                loop {
                    let t = if k <= bias {
                        TMIN
                    } else if k >= bias + TMAX {
                        TMAX
                    } else {
                        k - bias
                    };
                    if q < t {
                        break;
                    }
                    let digit = t + ((q - t) % (BASE - t));
                    let ch = if digit < 26 {
                        (b'a' + digit as u8) as char
                    } else {
                        (b'0' + (digit - 26) as u8) as char
                    };
                    output.push(ch);
                    q = (q - t) / (BASE - t);
                    k += BASE;
                }
                let digit = q;
                let ch = if digit < 26 {
                    (b'a' + digit as u8) as char
                } else {
                    (b'0' + (digit - 26) as u8) as char
                };
                output.push(ch);
                bias = adapt_bias(delta, (handled + 1) as u32, handled == basic);
                delta = 0;
                handled += 1;
            }
        }
        delta = delta.checked_add(1)?;
        n = n.checked_add(1)?;
    }
    Some(output)
}

fn decode_digit(byte: u8) -> Option<u32> {
    match byte {
        b'a'..=b'z' => Some((byte - b'a') as u32),
        b'A'..=b'Z' => Some((byte - b'A') as u32),
        b'0'..=b'9' => Some((byte - b'0' + 26) as u32),
        _ => None,
    }
}

fn punycode_decode(input: &str) -> Option<String> {
    const BASE: u32 = 36;
    const TMIN: u32 = 1;
    const TMAX: u32 = 26;
    let bytes = input.as_bytes();
    let (basic, encoded) = match input.rfind('-') {
        Some(index) => (&input[..index], &bytes[index + 1..]),
        None => ("", bytes),
    };
    let mut output: Vec<u32> = basic.chars().map(|ch| ch as u32).collect();
    let mut n = 128u32;
    let mut i = 0u32;
    let mut bias = 72u32;
    let mut index = 0usize;
    while index < encoded.len() {
        let old_i = i;
        let mut weight = 1u32;
        let mut k = BASE;
        loop {
            let byte = *encoded.get(index)?;
            index += 1;
            let digit = decode_digit(byte)?;
            i = i.checked_add(digit.checked_mul(weight)?)?;
            let t = if k <= bias {
                TMIN
            } else if k >= bias + TMAX {
                TMAX
            } else {
                k - bias
            };
            if digit < t {
                break;
            }
            weight = weight.checked_mul(BASE - t)?;
            k += BASE;
        }
        let out_len = output.len() as u32 + 1;
        bias = adapt_bias(i - old_i, out_len, old_i == 0);
        n = n.checked_add(i / out_len)?;
        i %= out_len;
        output.insert(i as usize, n);
        i += 1;
    }
    let chars: Option<Vec<char>> = output.into_iter().map(char::from_u32).collect();
    Some(chars?.into_iter().collect())
}

pub(crate) fn domain_to_ascii(domain: &str) -> String {
    domain
        .split('.')
        .map(|label| {
            if label.is_ascii() {
                label.to_ascii_lowercase()
            } else {
                punycode_encode(label)
                    .map(|encoded| format!("xn--{encoded}"))
                    .unwrap_or_else(|| label.to_ascii_lowercase())
            }
        })
        .collect::<Vec<_>>()
        .join(".")
}

pub(crate) fn domain_to_unicode(domain: &str) -> String {
    domain
        .split('.')
        .map(|label| {
            let lower = label.to_ascii_lowercase();
            if let Some(rest) = lower.strip_prefix("xn--") {
                punycode_decode(rest).unwrap_or(lower)
            } else {
                lower
            }
        })
        .collect::<Vec<_>>()
        .join(".")
}

fn normalize_pathname(path: &str, special: bool) -> String {
    let input = if special {
        path.replace('\\', "/")
    } else {
        path.to_string()
    };
    let path = input
        .replace(' ', "%20")
        .replace('\t', "%09")
        .replace('\n', "%0A");
    let absolute = path.starts_with('/');
    let trailing = path.ends_with('/')
        || path.ends_with("/.")
        || path.ends_with("/..")
        || path == "."
        || path == "..";
    let mut segments: Vec<&str> = Vec::new();
    for segment in path.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                if let Some(last) = segments.last() {
                    if *last != ".." {
                        segments.pop();
                    } else if !absolute {
                        segments.push("..");
                    }
                } else if !absolute {
                    segments.push("..");
                }
            }
            other => segments.push(other),
        }
    }
    let mut out = String::new();
    if absolute {
        out.push('/');
    }
    out.push_str(&segments.join("/"));
    if trailing && !out.ends_with('/') {
        out.push('/');
    }
    if out.is_empty() && special {
        out.push('/');
    }
    out
}

fn parse_authority(authority: &str, scheme: &str, state: &mut UrlState) -> Option<()> {
    let (userinfo, hostport) = match authority.rfind('@') {
        Some(index) => (Some(&authority[..index]), &authority[index + 1..]),
        None => (None, authority),
    };
    if let Some(info) = userinfo {
        let (username, password) = match info.split_once(':') {
            Some((username, password)) => (username, password),
            None => (info, ""),
        };
        state.username = username.to_string();
        state.password = password.to_string();
    }
    let (host, port) = if hostport.starts_with('[') {
        let end = hostport.find(']')?;
        let host = &hostport[..=end];
        let rest = &hostport[end + 1..];
        let port = rest.strip_prefix(':').unwrap_or(rest);
        (host, port)
    } else {
        match hostport.rsplit_once(':') {
            Some((host, "")) => (host, ""),
            Some((host, port)) if port.bytes().all(|byte| byte.is_ascii_digit()) => (host, port),
            Some(_) => return None,
            None => (hostport, ""),
        }
    };
    if scheme != "file" && is_special_scheme(scheme) && host.is_empty() {
        return None;
    }
    state.hostname = domain_to_ascii(host);
    if !port.is_empty() {
        let number: u32 = port.parse().ok()?;
        if number > 65535 {
            return None;
        }
        if default_port(scheme) == Some(number) {
            state.port.clear();
        } else {
            state.port = number.to_string();
        }
    }
    Some(())
}

pub(crate) fn parse_absolute(raw: &str) -> Option<UrlState> {
    let input = raw.trim_matches(|ch: char| ch <= ' ');
    if input.is_empty() {
        return None;
    }
    let (without_hash, fragment) = match input.find('#') {
        Some(index) => (&input[..index], Some(&input[index + 1..])),
        None => (input, None),
    };
    let (without_query, query) = match without_hash.find('?') {
        Some(index) => (&without_hash[..index], Some(&without_hash[index + 1..])),
        None => (without_hash, None),
    };
    let colon = without_query.find(':')?;
    if colon == 0 {
        return None;
    }
    let scheme_raw = &without_query[..colon];
    let mut chars = scheme_raw.chars();
    let first = chars.next()?;
    if !first.is_ascii_alphabetic()
        || !chars.all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '+' | '-' | '.'))
    {
        return None;
    }
    let scheme = scheme_raw.to_ascii_lowercase();
    let special = is_special_scheme(&scheme);
    let rest = &without_query[colon + 1..];
    let mut state = UrlState::new();
    state.protocol = format!("{scheme}:");
    if let Some(after) = rest.strip_prefix("//") {
        state.has_authority = true;
        let split = after
            .find(|ch| ch == '/' || (special && ch == '\\'))
            .unwrap_or(after.len());
        let authority = &after[..split];
        let path = &after[split..];
        parse_authority(authority, &scheme, &mut state)?;
        state.pathname = if path.is_empty() && special {
            "/".to_string()
        } else {
            normalize_pathname(path, special)
        };
    } else if special {
        state.has_authority = true;
        if scheme == "file" {
            let path = if rest.starts_with('/') {
                rest.to_string()
            } else if rest.is_empty() {
                "/".to_string()
            } else {
                format!("/{rest}")
            };
            state.pathname = normalize_pathname(&path, true);
        } else {
            let after = rest.strip_prefix('/').unwrap_or(rest);
            let split = after.find('/').unwrap_or(after.len());
            let authority = &after[..split];
            let path = &after[split..];
            parse_authority(authority, &scheme, &mut state)?;
            state.pathname = if path.is_empty() {
                "/".to_string()
            } else {
                normalize_pathname(path, true)
            };
        }
    } else {
        state.has_authority = false;
        state.pathname = normalize_pathname(rest, false);
    }
    if let Some(query) = query
        && !query.is_empty()
    {
        state.search = format!("?{}", query);
    }
    if let Some(fragment) = fragment
        && !fragment.is_empty()
    {
        state.hash = format!("#{}", fragment);
    }
    Some(state)
}

fn split_relative(input: &str) -> (&str, Option<&str>, Option<&str>) {
    let (without_hash, fragment) = match input.find('#') {
        Some(index) => (&input[..index], Some(&input[index + 1..])),
        None => (input, None),
    };
    let (path, query) = match without_hash.find('?') {
        Some(index) => (&without_hash[..index], Some(&without_hash[index + 1..])),
        None => (without_hash, None),
    };
    (path, query, fragment)
}

fn parse_relative(base: &UrlState, raw: &str) -> Option<UrlState> {
    let input = raw.trim_matches(|ch: char| ch <= ' ');
    if input.is_empty() {
        let mut state = base.clone();
        state.hash.clear();
        return Some(state);
    }
    let special = is_special_scheme(base.scheme());
    if let Some(rest) = input.strip_prefix('#') {
        let mut state = base.clone();
        state.hash = if rest.is_empty() {
            String::new()
        } else {
            format!("#{rest}")
        };
        return Some(state);
    }
    if input.starts_with('?') {
        let (_, query, fragment) = split_relative(input);
        let mut state = base.clone();
        state.search = match query {
            Some(query) if !query.is_empty() => format!("?{query}"),
            _ => String::new(),
        };
        state.hash = match fragment {
            Some(fragment) if !fragment.is_empty() => format!("#{fragment}"),
            _ => String::new(),
        };
        return Some(state);
    }
    if input.starts_with("//") {
        return parse_absolute(&format!("{}{}", base.protocol, input));
    }
    let (path, query, fragment) = split_relative(input);
    let search = match query {
        Some(query) if !query.is_empty() => format!("?{query}"),
        _ => String::new(),
    };
    let hash = match fragment {
        Some(fragment) if !fragment.is_empty() => format!("#{fragment}"),
        _ => String::new(),
    };
    let mut state = base.clone();
    state.search = search;
    state.hash = hash;
    if path.starts_with('/') {
        state.pathname = normalize_pathname(path, special);
    } else if path.is_empty() {
        // Query/fragment only relative reference.
    } else {
        let directory = match base.pathname.rfind('/') {
            Some(index) => &base.pathname[..=index],
            None => "/",
        };
        state.pathname = normalize_pathname(&format!("{directory}{path}"), special);
    }
    Some(state)
}

fn create_url_object(realm: &mut Realm, state: UrlState, search_params: Option<ObjRef>) -> ObjRef {
    let object = realm.object();
    if let Some(prototype) = class_prototype(realm) {
        object.borrow_mut().set_proto(Some(prototype));
    }
    write_state(&object, &state);
    let params = search_params
        .unwrap_or_else(|| search_params::create(realm, &state.search));
    search_params::set_parent(&params, &object);
    shared::set_hidden(
        &object,
        "url_search_params",
        JsValue::Object(params),
    );
    object
}

fn value_to_string(realm: &mut Realm, value: &JsValue) -> JsResult<String> {
    if let JsValue::Object(object) = value
        && let Some(state) = read_state(object)
    {
        return Ok(state.href());
    }
    if let JsValue::String(text) = value {
        return Ok(text.to_string());
    }
    crate::vm::to_string(realm, value.clone())
}

fn parse_with_base(
    realm: &mut Realm,
    input: &JsValue,
    base: Option<&JsValue>,
) -> JsResult<Option<UrlState>> {
    let input_text = value_to_string(realm, input)?;
    if let Some(base) = base
        && !base.is_undefined()
        && !base.is_null()
    {
        let base_text = value_to_string(realm, base)?;
        let base_state = parse_absolute(&base_text)
            .ok_or_else(|| realm.type_error("Invalid base URL"))?;
        if let Some(state) = parse_absolute(&input_text) {
            return Ok(Some(state));
        }
        return Ok(parse_relative(&base_state, &input_text));
    }
    Ok(parse_absolute(&input_text))
}

fn constructor(
    realm: &mut Realm,
    this: &JsValue,
    arguments: &[JsValue],
) -> JsResult<JsValue> {
    let input = crate::builtins::arg(arguments, 0);
    let base = arguments.get(1);
    let state = parse_with_base(realm, &input, base)?
        .ok_or_else(|| realm.type_error("Invalid URL"))?;
    let object = match shared::hidden_object(this) {
        Some(object) if !object.borrow().is_function() => object,
        _ => realm.object(),
    };
    if let Some(prototype) = class_prototype(realm) {
        object.borrow_mut().set_proto(Some(prototype));
    }
    write_state(&object, &state);
    let params = search_params::create(realm, &state.search);
    search_params::set_parent(&params, &object);
    shared::set_hidden(&object, "url_search_params", JsValue::Object(params));
    Ok(JsValue::Object(object))
}

fn this_object(realm: &Realm, this: &JsValue) -> JsResult<ObjRef> {
    shared::require_this(realm, this, "URL")
}

fn current_state(realm: &Realm, this: &JsValue) -> JsResult<(ObjRef, UrlState)> {
    let object = this_object(realm, this)?;
    let state = read_state(&object).ok_or_else(|| realm.type_error("Invalid URL"))?;
    Ok((object, state))
}

fn sync_params(realm: &mut Realm, object: &ObjRef, search: &str) {
    if let Some(JsValue::Object(params)) = shared::get_hidden(object, "url_search_params") {
        search_params::reset_from_search(realm, &params, search);
    }
}

fn update_state(realm: &mut Realm, object: &ObjRef, state: &UrlState, sync: bool) {
    write_state(object, state);
    if sync {
        sync_params(realm, object, &state.search);
    }
}

fn get_href(realm: &mut Realm, this: &JsValue, _arguments: &[JsValue]) -> JsResult<JsValue> {
    let (_, state) = current_state(realm, this)?;
    Ok(JsValue::string(state.href()))
}

fn set_href(realm: &mut Realm, this: &JsValue, arguments: &[JsValue]) -> JsResult<JsValue> {
    let (object, _) = current_state(realm, this)?;
    let input = crate::builtins::arg(arguments, 0);
    let text = crate::vm::to_string(realm, input)?;
    let state = parse_absolute(&text).ok_or_else(|| realm.type_error("Invalid URL"))?;
    update_state(realm, &object, &state, true);
    Ok(JsValue::Undefined)
}

fn get_protocol(realm: &mut Realm, this: &JsValue, _arguments: &[JsValue]) -> JsResult<JsValue> {
    let (_, state) = current_state(realm, this)?;
    Ok(JsValue::string(state.protocol))
}

fn set_protocol(realm: &mut Realm, this: &JsValue, arguments: &[JsValue]) -> JsResult<JsValue> {
    let (object, mut state) = current_state(realm, this)?;
    let mut value = crate::vm::to_string(realm, crate::builtins::arg(arguments, 0))?;
    if !value.ends_with(':') {
        value.push(':');
    }
    value = value.to_ascii_lowercase();
    state.protocol = value;
    if let Some(port) = state.port.parse::<u32>().ok()
        && default_port(state.scheme()) == Some(port)
    {
        state.port.clear();
    }
    update_state(realm, &object, &state, false);
    Ok(JsValue::Undefined)
}

fn get_host(realm: &mut Realm, this: &JsValue, _arguments: &[JsValue]) -> JsResult<JsValue> {
    let (_, state) = current_state(realm, this)?;
    Ok(JsValue::string(state.host()))
}

fn set_host(realm: &mut Realm, this: &JsValue, arguments: &[JsValue]) -> JsResult<JsValue> {
    let (object, mut state) = current_state(realm, this)?;
    let host = crate::vm::to_string(realm, crate::builtins::arg(arguments, 0))?;
    if host.is_empty() {
        state.hostname.clear();
        state.port.clear();
    } else {
        let mut temporary = UrlState::new();
        temporary.protocol = state.protocol.clone();
        parse_authority(&host, state.scheme(), &mut temporary);
        state.hostname = temporary.hostname;
        state.port = temporary.port;
    }
    update_state(realm, &object, &state, false);
    Ok(JsValue::Undefined)
}

fn get_hostname(realm: &mut Realm, this: &JsValue, _arguments: &[JsValue]) -> JsResult<JsValue> {
    let (_, state) = current_state(realm, this)?;
    Ok(JsValue::string(state.hostname))
}

fn set_hostname(realm: &mut Realm, this: &JsValue, arguments: &[JsValue]) -> JsResult<JsValue> {
    let (object, mut state) = current_state(realm, this)?;
    let hostname = crate::vm::to_string(realm, crate::builtins::arg(arguments, 0))?;
    state.hostname = domain_to_ascii(&hostname);
    update_state(realm, &object, &state, false);
    Ok(JsValue::Undefined)
}

fn get_port(realm: &mut Realm, this: &JsValue, _arguments: &[JsValue]) -> JsResult<JsValue> {
    let (_, state) = current_state(realm, this)?;
    Ok(JsValue::string(state.port))
}

fn set_port(realm: &mut Realm, this: &JsValue, arguments: &[JsValue]) -> JsResult<JsValue> {
    let (object, mut state) = current_state(realm, this)?;
    let value = crate::builtins::arg(arguments, 0);
    let port = if value.is_null() || value.is_undefined() {
        String::new()
    } else if let Some(number) = value.as_number() {
        if number < 0.0 {
            return Ok(JsValue::Undefined);
        }
        (number as u32).to_string()
    } else {
        crate::vm::to_string(realm, value)?
    };
    let port: String = port
        .chars()
        .filter(|ch| !matches!(ch, '\t' | '\n' | '\r'))
        .collect();
    if port.is_empty() {
        state.port.clear();
    } else if let Ok(number) = port.parse::<u32>()
        && number <= 65535
    {
        if default_port(state.scheme()) == Some(number) {
            state.port.clear();
        } else {
            state.port = number.to_string();
        }
    }
    update_state(realm, &object, &state, false);
    Ok(JsValue::Undefined)
}

fn get_pathname(realm: &mut Realm, this: &JsValue, _arguments: &[JsValue]) -> JsResult<JsValue> {
    let (_, state) = current_state(realm, this)?;
    Ok(JsValue::string(state.pathname))
}

fn set_pathname(realm: &mut Realm, this: &JsValue, arguments: &[JsValue]) -> JsResult<JsValue> {
    let (object, mut state) = current_state(realm, this)?;
    let path = crate::vm::to_string(realm, crate::builtins::arg(arguments, 0))?;
    state.pathname = normalize_pathname(&path, is_special_scheme(state.scheme()));
    update_state(realm, &object, &state, false);
    Ok(JsValue::Undefined)
}

fn get_search(realm: &mut Realm, this: &JsValue, _arguments: &[JsValue]) -> JsResult<JsValue> {
    let (_, state) = current_state(realm, this)?;
    Ok(JsValue::string(state.search))
}

fn set_search(realm: &mut Realm, this: &JsValue, arguments: &[JsValue]) -> JsResult<JsValue> {
    let (object, mut state) = current_state(realm, this)?;
    let value = crate::vm::to_string(realm, crate::builtins::arg(arguments, 0))?;
    if value.is_empty() || value == "?" {
        state.search.clear();
    } else if value.starts_with('?') {
        state.search = value;
    } else {
        state.search = format!("?{value}");
    }
    update_state(realm, &object, &state, true);
    Ok(JsValue::Undefined)
}

fn get_hash(realm: &mut Realm, this: &JsValue, _arguments: &[JsValue]) -> JsResult<JsValue> {
    let (_, state) = current_state(realm, this)?;
    Ok(JsValue::string(state.hash))
}

fn set_hash(realm: &mut Realm, this: &JsValue, arguments: &[JsValue]) -> JsResult<JsValue> {
    let (object, mut state) = current_state(realm, this)?;
    let value = crate::vm::to_string(realm, crate::builtins::arg(arguments, 0))?;
    let value = value.strip_prefix('#').unwrap_or(&value);
    state.hash = if value.is_empty() {
        String::new()
    } else {
        format!("#{}", value.replace(' ', "%20"))
    };
    update_state(realm, &object, &state, false);
    Ok(JsValue::Undefined)
}

fn get_username(realm: &mut Realm, this: &JsValue, _arguments: &[JsValue]) -> JsResult<JsValue> {
    let (_, state) = current_state(realm, this)?;
    Ok(JsValue::string(state.username))
}

fn set_username(realm: &mut Realm, this: &JsValue, arguments: &[JsValue]) -> JsResult<JsValue> {
    let (object, mut state) = current_state(realm, this)?;
    state.username = crate::vm::to_string(realm, crate::builtins::arg(arguments, 0))?;
    update_state(realm, &object, &state, false);
    Ok(JsValue::Undefined)
}

fn get_password(realm: &mut Realm, this: &JsValue, _arguments: &[JsValue]) -> JsResult<JsValue> {
    let (_, state) = current_state(realm, this)?;
    Ok(JsValue::string(state.password))
}

fn set_password(realm: &mut Realm, this: &JsValue, arguments: &[JsValue]) -> JsResult<JsValue> {
    let (object, mut state) = current_state(realm, this)?;
    state.password = crate::vm::to_string(realm, crate::builtins::arg(arguments, 0))?;
    update_state(realm, &object, &state, false);
    Ok(JsValue::Undefined)
}

fn get_origin(realm: &mut Realm, this: &JsValue, _arguments: &[JsValue]) -> JsResult<JsValue> {
    let (_, state) = current_state(realm, this)?;
    Ok(JsValue::string(state.origin()))
}

fn get_search_params(realm: &mut Realm, this: &JsValue, _arguments: &[JsValue]) -> JsResult<JsValue> {
    let object = this_object(realm, this)?;
    Ok(shared::get_hidden(&object, "url_search_params").unwrap_or(JsValue::Undefined))
}

fn url_to_string(realm: &mut Realm, this: &JsValue, _arguments: &[JsValue]) -> JsResult<JsValue> {
    get_href(realm, this, &[])
}

fn can_parse(
    realm: &mut Realm,
    _this: &JsValue,
    arguments: &[JsValue],
) -> JsResult<JsValue> {
    let input = crate::builtins::arg(arguments, 0);
    let base = arguments.get(1);
    match parse_with_base(realm, &input, base) {
        Ok(Some(_)) => Ok(JsValue::Bool(true)),
        Ok(None) | Err(_) => Ok(JsValue::Bool(false)),
    }
}

fn parse_static(
    realm: &mut Realm,
    _this: &JsValue,
    arguments: &[JsValue],
) -> JsResult<JsValue> {
    let input = crate::builtins::arg(arguments, 0);
    let base = arguments.get(1);
    match parse_with_base(realm, &input, base) {
        Ok(Some(state)) => Ok(JsValue::Object(create_url_object(realm, state, None))),
        _ => Ok(JsValue::Null),
    }
}

pub(crate) fn install(realm: &mut Realm) {
    let (constructor, prototype) = shared::install_global_class(realm, "URL", 1, constructor);
    shared::define_accessor(
        realm,
        &prototype,
        "href",
        get_href,
        Some(Rc::new(set_href)),
    );
    shared::define_accessor(realm, &prototype, "protocol", get_protocol, Some(Rc::new(set_protocol)));
    shared::define_accessor(realm, &prototype, "host", get_host, Some(Rc::new(set_host)));
    shared::define_accessor(realm, &prototype, "hostname", get_hostname, Some(Rc::new(set_hostname)));
    shared::define_accessor(realm, &prototype, "port", get_port, Some(Rc::new(set_port)));
    shared::define_accessor(realm, &prototype, "pathname", get_pathname, Some(Rc::new(set_pathname)));
    shared::define_accessor(realm, &prototype, "search", get_search, Some(Rc::new(set_search)));
    shared::define_accessor(realm, &prototype, "hash", get_hash, Some(Rc::new(set_hash)));
    shared::define_accessor(realm, &prototype, "username", get_username, Some(Rc::new(set_username)));
    shared::define_accessor(realm, &prototype, "password", get_password, Some(Rc::new(set_password)));
    shared::define_getter(realm, &prototype, "origin", get_origin);
    shared::define_getter(realm, &prototype, "searchParams", get_search_params);
    shared::define_to_string_tag(realm, &prototype, "URL");
    shared::set_method(realm, &prototype, "toString", 0, url_to_string);
    shared::set_method(realm, &prototype, "toJSON", 0, url_to_string);
    shared::set_method(realm, &constructor, "canParse", 1, can_parse);
    shared::set_method(realm, &constructor, "parse", 1, parse_static);
}

pub(crate) fn to_http_options(realm: &mut Realm, value: &JsValue) -> JsResult<JsValue> {
    let JsValue::Object(object) = value else {
        return Err(realm.type_error("Expected a URL object"));
    };
    let state = read_state(object).ok_or_else(|| realm.type_error("Expected a URL object"))?;
    let result = realm.object();
    shared::set_property(&result, "protocol", JsValue::string(state.protocol.clone()));
    shared::set_property(&result, "hostname", JsValue::string(state.hostname.clone()));
    let fragment = state.hash.strip_prefix('#').unwrap_or("");
    if !fragment.is_empty() {
        shared::set_property(&result, "hash", JsValue::string(fragment));
    }
    shared::set_property(&result, "pathname", JsValue::string(state.pathname.clone()));
    let path = format!("{}{}", state.pathname, state.search);
    shared::set_property(&result, "path", JsValue::string(path));
    if !state.search.is_empty() {
        shared::set_property(&result, "search", JsValue::string(state.search.clone()));
    }
    shared::set_property(&result, "href", JsValue::string(state.href()));
    if !state.username.is_empty() {
        let auth = if state.password.is_empty() {
            state.username.clone()
        } else {
            format!("{}:{}", state.username, state.password)
        };
        shared::set_property(&result, "auth", JsValue::string(auth));
    }
    if !state.port.is_empty() {
        shared::set_property(&result, "port", JsValue::string(state.port.clone()));
    }
    Ok(JsValue::Object(result))
}

pub(crate) fn format_url(
    realm: &mut Realm,
    arguments: &[JsValue],
) -> JsResult<JsValue> {
    let url = crate::builtins::arg(arguments, 0);
    let state = match &url {
        JsValue::Object(object) => read_state(object),
        _ => None,
    };
    let state = match state {
        Some(state) => state,
        None => {
            let text = crate::vm::to_string(realm, url)?;
            parse_absolute(&text)
                .ok_or_else(|| realm.type_error("Invalid URL"))?
        }
    };
    let mut include_fragment = true;
    let mut include_auth = true;
    let mut include_search = true;
    let mut unicode = false;
    if let Some(JsValue::Object(options)) = arguments.get(1) {
        let get = |realm: &mut Realm, name: &str| -> JsResult<Option<JsValue>> {
            let key = PropKey::from(name);
            if !options.borrow().has_own(&key) {
                return Ok(None);
            }
            Ok(Some(crate::vm::get_value_property(
                realm,
                &JsValue::Object(options.clone()),
                &key,
            )?))
        };
        if let Some(value) = get(realm, "fragment")? {
            include_fragment = crate::vm::to_boolean(&value);
        }
        if let Some(value) = get(realm, "auth")? {
            include_auth = crate::vm::to_boolean(&value);
        }
        if let Some(value) = get(realm, "search")? {
            include_search = crate::vm::to_boolean(&value);
        }
        if let Some(value) = get(realm, "unicode")? {
            unicode = crate::vm::to_boolean(&value);
        }
    }
    let mut result = format!("{}//", state.protocol);
    if include_auth && !state.username.is_empty() {
        result.push_str(&state.username);
        if !state.password.is_empty() {
            result.push(':');
            result.push_str(&state.password);
        }
        result.push('@');
    }
    result.push_str(&if unicode {
        domain_to_unicode(&state.hostname)
    } else {
        state.hostname.clone()
    });
    if !state.port.is_empty() {
        result.push(':');
        result.push_str(&state.port);
    }
    result.push_str(&state.pathname);
    if include_search {
        result.push_str(&state.search);
    }
    if include_fragment {
        result.push_str(&state.hash);
    }
    Ok(JsValue::string(result))
}

pub(crate) fn path_to_file_url(realm: &mut Realm, arguments: &[JsValue]) -> JsResult<JsValue> {
    let path = crate::vm::to_string(realm, crate::builtins::arg(arguments, 0))?;
    let path = path.replace('\\', "/");
    let pathname = if path.starts_with('/') {
        path
    } else {
        format!("/{path}")
    };
    let state = UrlState {
        protocol: "file:".into(),
        username: String::new(),
        password: String::new(),
        hostname: String::new(),
        port: String::new(),
        pathname: pathname.replace(' ', "%20"),
        search: String::new(),
        hash: String::new(),
        has_authority: true,
    };
    Ok(JsValue::Object(create_url_object(realm, state, None)))
}

pub(crate) fn file_url_to_path(realm: &mut Realm, arguments: &[JsValue]) -> JsResult<JsValue> {
    let value = crate::builtins::arg(arguments, 0);
    let href = value_to_string(realm, &value)?;
    if !href.starts_with("file:") {
        return Err(realm.type_error("The URL must be of scheme file"));
    }
    let rest = href.strip_prefix("file://").unwrap_or_else(|| {
        href.strip_prefix("file:").unwrap_or(&href)
    });
    Ok(JsValue::string(text::percent_decode(rest, false)))
}
