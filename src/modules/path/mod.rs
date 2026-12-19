//! `path` module, following LLRT's platform-native path implementation.

use std::borrow::Cow;
use std::path::{Component, Path, PathBuf, MAIN_SEPARATOR, MAIN_SEPARATOR_STR};

use crate::runtime::Realm;
use crate::value::{JsResult, JsValue};

use super::{argument, set, set_method, string_argument};

const DELIMITER: &str = if cfg!(windows) { ";" } else { ":" };

pub(crate) fn module(realm: &mut Realm) -> JsValue {
    let path = realm.object();
    set(&path, "sep", JsValue::string(MAIN_SEPARATOR_STR));
    set(&path, "delimiter", JsValue::string(DELIMITER));

    set_method(realm, &path, "dirname", 1, dirname);
    set_method(realm, &path, "basename", 2, basename);
    set_method(realm, &path, "extname", 1, extname);
    set_method(realm, &path, "format", 1, format);
    set_method(realm, &path, "parse", 1, parse);
    set_method(realm, &path, "join", 0, join);
    set_method(realm, &path, "resolve", 0, resolve);
    set_method(realm, &path, "relative", 2, relative);
    set_method(realm, &path, "normalize", 1, normalize);
    set_method(realm, &path, "isAbsolute", 1, is_absolute);
    set_method(
        realm,
        &path,
        "toNamespacedPath",
        1,
        |realm, _, arguments| Ok(JsValue::string(string_argument(realm, arguments, 0)?)),
    );
    set(&path, "posix", JsValue::Object(path.clone()));
    set(&path, "win32", JsValue::Object(path.clone()));
    JsValue::Object(path)
}

#[cfg(windows)]
fn find_next_separator(s: &str) -> Option<usize> {
    s.find(['\\', '/'])
}

#[cfg(not(windows))]
fn find_next_separator(s: &str) -> Option<usize> {
    s.find(MAIN_SEPARATOR)
}

#[cfg(windows)]
fn find_last_sep(path: &str) -> Option<usize> {
    path.rfind(['\\', '/'])
}

#[cfg(not(windows))]
fn find_last_sep(path: &str) -> Option<usize> {
    path.rfind(MAIN_SEPARATOR)
}

fn find_dirname_end(bytes: &[u8], offset: usize) -> Option<usize> {
    let mut matched_slash = true;
    for i in (offset..bytes.len()).rev() {
        #[cfg(windows)]
        let is_separator = bytes[i] == b'/' || bytes[i] == b'\\';
        #[cfg(not(windows))]
        let is_separator = bytes[i] == b'/';
        if is_separator {
            if !matched_slash {
                return Some(i);
            }
        } else {
            matched_slash = false;
        }
    }
    None
}

#[cfg(windows)]
fn is_sep(c: u8) -> bool {
    c == b'/' || c == b'\\'
}

#[cfg(windows)]
fn is_drive_letter(c: u8) -> bool {
    c.is_ascii_alphabetic()
}

#[cfg(windows)]
fn parse_unc_root(bytes: &[u8], len: usize) -> Option<(usize, usize)> {
    let mut j = 2;
    while j < len && !is_sep(bytes[j]) {
        j += 1;
    }
    if j >= len || j == 2 {
        return None;
    }
    while j < len && is_sep(bytes[j]) {
        j += 1;
    }
    if j >= len {
        return None;
    }
    let share_start = j;
    while j < len && !is_sep(bytes[j]) {
        j += 1;
    }
    if j == share_start || j == len {
        return None;
    }
    Some((j + 1, j + 1))
}

fn dirname_value(path: &str) -> String {
    let len = path.len();
    if len == 0 {
        return ".".to_string();
    }
    let bytes = path.as_bytes();
    #[cfg(windows)]
    {
        if len == 1 {
            return if is_sep(bytes[0]) {
                path.to_string()
            } else {
                ".".to_string()
            };
        }
        let (root_end, offset) = if is_sep(bytes[0]) {
            if is_sep(bytes[1]) {
                parse_unc_root(bytes, len).unwrap_or((1, 1))
            } else {
                (1, 1)
            }
        } else if bytes.len() > 1 && is_drive_letter(bytes[0]) && bytes[1] == b':' {
            let r = if len > 2 && is_sep(bytes[2]) {
                3
            } else {
                2
            };
            (r, r)
        } else {
            (0, 0)
        };
        let end = find_dirname_end(bytes, offset);
        match end {
            Some(e) => path[..e].to_string(),
            None if root_end > 0 => path[..root_end].to_string(),
            None => ".".to_string(),
        }
    }
    #[cfg(not(windows))]
    {
        if len == 1 {
            return if bytes[0] == b'/' {
                path.to_string()
            } else {
                ".".to_string()
            };
        }
        let has_root = bytes[0] == b'/';
        let end = find_dirname_end(bytes, 1);
        match end {
            Some(e) if has_root && e == 1 => "//".to_string(),
            Some(e) => path[..e].to_string(),
            None if has_root => "/".to_string(),
            None => ".".to_string(),
        }
    }
}

fn name_extname(path: &str) -> (&str, &str) {
    let path = strip_trailing_seps(path);
    let sep_pos = find_last_sep(path);
    let path = match sep_pos {
        Some(index) => &path[index + 1..],
        None => path,
    };
    match path.rfind('.') {
        Some(index) if index > 0 && path != ".." => path.split_at(index),
        _ => (path, ""),
    }
}

fn strip_trailing_seps(mut path: &str) -> &str {
    while ends_with_sep(path) && !path.is_empty() {
        path = &path[..path.len() - 1];
    }
    path
}

fn basename_value(path: &str, suffix: Option<&str>) -> String {
    if path.is_empty() || path == MAIN_SEPARATOR_STR {
        return String::new();
    }
    #[cfg(windows)]
    if path == "/" {
        return String::new();
    }
    let (base, ext) = name_extname(path);
    let mut name = format!("{base}{ext}");
    if let Some(suffix) = suffix {
        if path == suffix {
            return String::new();
        }
        if name.len() > suffix.len() && name.ends_with(suffix) {
            name.truncate(name.len() - suffix.len());
        }
    }
    name
}

fn dirname(realm: &mut Realm, _this: &JsValue, arguments: &[JsValue]) -> JsResult<JsValue> {
    let value = string_argument(realm, arguments, 0)?;
    Ok(JsValue::string(dirname_value(&value)))
}

fn basename(realm: &mut Realm, _this: &JsValue, arguments: &[JsValue]) -> JsResult<JsValue> {
    let value = string_argument(realm, arguments, 0)?;
    let suffix = match argument(arguments, 1) {
        JsValue::Undefined | JsValue::Null => None,
        value => Some(crate::vm::to_string(realm, value)?),
    };
    Ok(JsValue::string(basename_value(&value, suffix.as_deref())))
}

fn extname(realm: &mut Realm, _this: &JsValue, arguments: &[JsValue]) -> JsResult<JsValue> {
    let value = string_argument(realm, arguments, 0)?;
    Ok(JsValue::string(name_extname(&value).1.to_string()))
}

fn format(realm: &mut Realm, _this: &JsValue, arguments: &[JsValue]) -> JsResult<JsValue> {
    let JsValue::Object(object) = argument(arguments, 0) else {
        return Err(realm.type_error("path.format expects an object"));
    };
    let mut get = |name: &str| -> JsResult<String> {
        let key = crate::object::PropKey::from(name);
        if !object.borrow().has_own(&key) {
            return Ok(String::new());
        }
        let value = crate::vm::get_value_property(realm, &JsValue::Object(object.clone()), &key)?;
        if value.is_nullish() {
            Ok(String::new())
        } else {
            crate::vm::to_string(realm, value)
        }
    };
    let dir = get("dir")?;
    let root = get("root")?;
    let base = get("base")?;
    let name = get("name")?;
    let ext = get("ext")?;

    let mut path = String::new();
    if !dir.is_empty() {
        path.push_str(&dir);
        if !ends_with_sep(&dir) {
            path.push(MAIN_SEPARATOR);
        }
    } else if !root.is_empty() {
        path.push_str(&root);
        if !ends_with_sep(&root) {
            path.push(MAIN_SEPARATOR);
        }
    }
    if !base.is_empty() {
        path.push_str(&base);
    } else {
        path.push_str(&name);
        if !ext.is_empty() {
            if !ext.starts_with('.') {
                path.push('.');
            }
            path.push_str(&ext);
        }
    }
    Ok(JsValue::string(path))
}

fn parse(realm: &mut Realm, _this: &JsValue, arguments: &[JsValue]) -> JsResult<JsValue> {
    let value = string_argument(realm, arguments, 0)?;
    let path = Path::new(&value);
    let parent = path
        .parent()
        .and_then(|parent| parent.to_str())
        .unwrap_or("");
    let filename = path.file_name().and_then(|name| name.to_str()).unwrap_or("");
    let (name, extension) = name_extname(filename);
    let root = path
        .components()
        .next()
        .and_then(|component| match component {
            Component::Prefix(prefix) => prefix.as_os_str().to_str(),
            Component::RootDir => component.as_os_str().to_str(),
            _ => Some(""),
        })
        .unwrap_or("");
    let result = realm.object();
    set(&result, "root", JsValue::string(root));
    set(&result, "dir", JsValue::string(parent));
    set(&result, "base", JsValue::string(format!("{name}{extension}")));
    set(&result, "ext", JsValue::string(extension));
    set(&result, "name", JsValue::string(name));
    Ok(JsValue::Object(result))
}

fn join(realm: &mut Realm, _this: &JsValue, arguments: &[JsValue]) -> JsResult<JsValue> {
    let mut parts = Vec::with_capacity(arguments.len());
    for index in 0..arguments.len() {
        parts.push(string_argument(realm, arguments, index)?);
    }
    Ok(JsValue::string(join_path(parts.iter().map(String::as_str))))
}

fn resolve(realm: &mut Realm, _this: &JsValue, arguments: &[JsValue]) -> JsResult<JsValue> {
    let mut parts = Vec::with_capacity(arguments.len());
    for index in 0..arguments.len() {
        parts.push(string_argument(realm, arguments, index)?);
    }
    let result = resolve_path(parts.iter().map(String::as_str))
        .map_err(|error| realm.error_object("Error", &error.to_string()))?;
    Ok(JsValue::string(result))
}

fn relative(realm: &mut Realm, _this: &JsValue, arguments: &[JsValue]) -> JsResult<JsValue> {
    let from = string_argument(realm, arguments, 0)?;
    let to = string_argument(realm, arguments, 1)?;
    let result = relative_paths(&from, &to)
        .map_err(|error| realm.error_object("Error", &error.to_string()))?;
    Ok(JsValue::string(result))
}

fn normalize(realm: &mut Realm, _this: &JsValue, arguments: &[JsValue]) -> JsResult<JsValue> {
    let value = string_argument(realm, arguments, 0)?;
    Ok(JsValue::string(join_path([value.as_str()])))
}

fn is_absolute(realm: &mut Realm, _this: &JsValue, arguments: &[JsValue]) -> JsResult<JsValue> {
    let value = string_argument(realm, arguments, 0)?;
    Ok(JsValue::Bool(is_absolute_path(&value)))
}

fn resolve_path<'a, I>(parts: I) -> std::io::Result<String>
where
    I: IntoIterator<Item = &'a str>,
{
    let cwd = std::env::current_dir()?;
    let mut result = cwd.to_string_lossy().into_owned();
    if !result.ends_with(MAIN_SEPARATOR) {
        result.push(MAIN_SEPARATOR);
    }
    Ok(join_resolve_path(parts, true, result, cwd))
}

fn join_path<'a, I>(parts: I) -> String
where
    I: IntoIterator<Item = &'a str>,
{
    join_resolve_path(parts, false, String::new(), PathBuf::new())
}

fn join_resolve_path<'a, I>(
    parts: I,
    resolve: bool,
    mut result: String,
    cwd: PathBuf,
) -> String
where
    I: IntoIterator<Item = &'a str>,
{
    let mut resolve_cow: Cow<'a, str>;
    let mut empty = true;
    let mut first = true;
    let mut prefix_len = 0;
    let mut index_stack = Vec::with_capacity(16);

    if ends_with_sep(&result) && result.len() > 1 {
        result.truncate(result.len() - 1);
    }

    for part in parts {
        let mut part_ref: &str = part;
        let mut start = 0;
        if resolve {
            if cfg!(not(windows)) {
                if part_ref.starts_with(MAIN_SEPARATOR) {
                    empty = false;
                    result = MAIN_SEPARATOR.to_string();
                    start = 1;
                }
            } else {
                if starts_with_sep(part_ref) {
                    let (prefix, _) = get_path_prefix(&cwd);
                    prefix_len = prefix.len();
                    result = prefix;
                    empty = false;
                    result.push(MAIN_SEPARATOR);
                } else {
                    let path_buf = PathBuf::from(part_ref);
                    if path_buf.is_absolute() {
                        empty = false;
                        let (prefix, mut components) = get_path_prefix(&path_buf);
                        if !prefix.is_empty() {
                            components.next();
                        }
                        prefix_len = prefix.len();
                        result = prefix;
                        result.push(MAIN_SEPARATOR);
                        resolve_cow = components
                            .map(|component| component.as_os_str().to_str().unwrap_or_default())
                            .collect::<Vec<&str>>()
                            .join(MAIN_SEPARATOR_STR)
                            .into();
                        part_ref = resolve_cow.as_ref();
                    }
                }
            }
        } else if starts_with_sep(part_ref) && empty && first {
            empty = false;
            result.push(MAIN_SEPARATOR);
            start = 1;
        }

        while start < part_ref.len() {
            let end = find_next_separator(&part_ref[start..])
                .map_or(part_ref.len(), |index| index + start);
            match &part_ref[start..end] {
                ".." => {
                    if let Some(last_index) = index_stack.pop() {
                        result.truncate(last_index);
                    } else if empty && resolve {
                        if let Some(last_index) = find_last_sep(&result) {
                            result.truncate(last_index);
                        }
                    } else if empty {
                        result.push_str("..");
                        result.push(MAIN_SEPARATOR);
                    }
                }
                "" | "." => {}
                sub_part => {
                    let len = result.len();
                    if !result.ends_with(MAIN_SEPARATOR) && !result.is_empty() {
                        result.push(MAIN_SEPARATOR);
                    }
                    result.push_str(sub_part);
                    result.push(MAIN_SEPARATOR);
                    index_stack.push(len);
                }
            }
            start = end + 1;
        }
        first &= part_ref.is_empty();
    }

    if !resolve && result.is_empty() {
        result.push('.');
    }
    if result.len() > prefix_len + 1 && ends_with_sep(&result) {
        result.truncate(result.len() - 1);
    }
    result
}

fn get_path_prefix(cwd: &Path) -> (String, std::iter::Peekable<std::path::Components<'_>>) {
    let mut components = cwd.components().peekable();
    let prefix = if let Some(Component::Prefix(prefix)) = components.peek() {
        prefix.as_os_str().to_str().unwrap_or_default().to_string()
    } else {
        String::new()
    };
    (prefix, components)
}

fn relative_paths(from: &str, to: &str) -> std::io::Result<String> {
    if from == to {
        return Ok(String::new());
    }
    let cwd = std::env::current_dir()?.to_string_lossy().into_owned();
    let from_owned;
    let from_ref = if !is_absolute_path(from) {
        from_owned = format!("{cwd}{MAIN_SEPARATOR_STR}{from}");
        from_owned.as_str()
    } else {
        from
    };
    let to_owned;
    let to_ref = if !is_absolute_path(to) {
        to_owned = format!("{cwd}{MAIN_SEPARATOR_STR}{to}");
        to_owned.as_str()
    } else {
        to
    };

    let mut from_index = 0;
    let mut to_index = 0;
    while from_index < from_ref.len() && to_index < to_ref.len() {
        let from_next = find_next_separator(&from_ref[from_index..])
            .unwrap_or(from_ref.len() - from_index)
            + from_index;
        let to_next = find_next_separator(&to_ref[to_index..])
            .unwrap_or(to_ref.len() - to_index)
            + to_index;
        if from_ref[from_index..from_next] != to_ref[to_index..to_next] {
            break;
        }
        from_index = from_next + 1;
        to_index = to_next + 1;
    }
    let mut relative = String::new();
    while from_index < from_ref.len() {
        let from_next = find_next_separator(&from_ref[from_index..])
            .unwrap_or(from_ref.len() - from_index)
            + from_index;
        if !relative.is_empty() {
            relative.push(MAIN_SEPARATOR);
        }
        relative.push_str("..");
        from_index = from_next + 1;
    }
    while to_index < to_ref.len() {
        let to_next = find_next_separator(&to_ref[to_index..])
            .unwrap_or(to_ref.len() - to_index)
            + to_index;
        if !relative.is_empty() {
            relative.push(MAIN_SEPARATOR);
        }
        let component = &to_ref[to_index..to_next];
        if component != "." {
            relative.push_str(component);
        }
        to_index = to_next + 1;
    }
    Ok(if relative.is_empty() {
        ".".to_string()
    } else {
        relative
    })
}

fn starts_with_sep(path: &str) -> bool {
    matches!(path.as_bytes().first().copied(), Some(b'/' | b'\\'))
}

#[cfg(windows)]
fn ends_with_sep(path: &str) -> bool {
    matches!(path.as_bytes().last().copied(), Some(b'/' | b'\\'))
}

#[cfg(not(windows))]
fn ends_with_sep(path: &str) -> bool {
    path.ends_with(MAIN_SEPARATOR)
}

#[cfg(windows)]
fn is_absolute_path(path: &str) -> bool {
    starts_with_sep(path) || PathBuf::from(path).is_absolute()
}

#[cfg(not(windows))]
fn is_absolute_path(path: &str) -> bool {
    path.starts_with(MAIN_SEPARATOR)
}
