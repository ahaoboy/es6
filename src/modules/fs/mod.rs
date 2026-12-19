//! Synchronous `fs` subset and `fs.promises`, modelled on LLRT's module.
//!
//! The engine has no thread pool, so promise variants perform the operation
//! immediately and return an already-settled promise.

use std::fs::Metadata;
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};
use std::time::UNIX_EPOCH;

use crate::object::{ObjectKind, ObjRef, PropKey, Property};
use crate::runtime::Realm;
use crate::value::{JsResult, JsValue};

use crate::modules::shared::{self, text};
use crate::modules::{argument, number_argument, set, set_method, string_argument};

const F_OK: i32 = 0;
const R_OK: i32 = 4;
const W_OK: i32 = 2;
const X_OK: i32 = 1;

fn cached_promises(realm: &mut Realm) -> ObjRef {
    if let Some(JsValue::Object(promises)) =
        shared::get_hidden(&realm.global, "fs_promises")
    {
        return promises;
    }
    let promises = promises_object(realm);
    shared::set_hidden(
        &realm.global,
        "fs_promises",
        JsValue::Object(promises.clone()),
    );
    promises
}

pub(crate) fn module(realm: &mut Realm) -> JsValue {
    let module = realm.object();
    let promises = cached_promises(realm);
    set(&module, "promises", JsValue::Object(promises));
    set_constants(realm, &module);

    set_method(realm, &module, "readFileSync", 2, read_file_sync);
    set_method(realm, &module, "writeFileSync", 3, write_file_sync);
    set_method(realm, &module, "appendFileSync", 3, append_file_sync);
    set_method(realm, &module, "existsSync", 1, exists_sync);
    set_method(realm, &module, "readdirSync", 2, readdir_sync);
    set_method(realm, &module, "mkdirSync", 2, mkdir_sync);
    set_method(realm, &module, "mkdtempSync", 2, mkdtemp_sync);
    set_method(realm, &module, "rmSync", 2, rm_sync);
    set_method(realm, &module, "rmdirSync", 2, rmdir_sync);
    set_method(realm, &module, "unlinkSync", 1, unlink_sync);
    set_method(realm, &module, "renameSync", 2, rename_sync);
    set_method(realm, &module, "copyFileSync", 3, copy_file_sync);
    set_method(realm, &module, "statSync", 2, stat_sync);
    set_method(realm, &module, "lstatSync", 2, lstat_sync);
    set_method(realm, &module, "realpathSync", 2, realpath_sync);
    set_method(realm, &module, "accessSync", 2, access_sync);
    set_method(realm, &module, "chmodSync", 2, chmod_sync);
    set_method(realm, &module, "symlinkSync", 3, symlink_sync);
    set_method(realm, &module, "readlinkSync", 1, readlink_sync);
    set_method(realm, &module, "linkSync", 2, link_sync);
    set_method(realm, &module, "truncateSync", 2, truncate_sync);
    set_method(realm, &module, "openSync", 3, open_sync);
    JsValue::Object(module)
}

pub(crate) fn promises_module(realm: &mut Realm) -> JsValue {
    JsValue::Object(cached_promises(realm))
}

fn set_constants(realm: &mut Realm, target: &ObjRef) {
    let constants = realm.object();
    set(&constants, "F_OK", JsValue::Int(F_OK));
    set(&constants, "R_OK", JsValue::Int(R_OK));
    set(&constants, "W_OK", JsValue::Int(W_OK));
    set(&constants, "X_OK", JsValue::Int(X_OK));
    set(target, "constants", JsValue::Object(constants));
}

fn promises_object(realm: &mut Realm) -> ObjRef {
    let promises = realm.object();
    set_constants(realm, &promises);
    set_method(realm, &promises, "readFile", 2, promise_read_file);
    set_method(realm, &promises, "writeFile", 3, promise_write_file);
    set_method(realm, &promises, "appendFile", 3, promise_append_file);
    set_method(realm, &promises, "readdir", 2, promise_readdir);
    set_method(realm, &promises, "mkdir", 2, promise_mkdir);
    set_method(realm, &promises, "mkdtemp", 2, promise_mkdtemp);
    set_method(realm, &promises, "rm", 2, promise_rm);
    set_method(realm, &promises, "rmdir", 2, promise_rmdir);
    set_method(realm, &promises, "unlink", 1, promise_unlink);
    set_method(realm, &promises, "rename", 2, promise_rename);
    set_method(realm, &promises, "copyFile", 3, promise_copy_file);
    set_method(realm, &promises, "stat", 2, promise_stat);
    set_method(realm, &promises, "lstat", 2, promise_lstat);
    set_method(realm, &promises, "realpath", 2, promise_realpath);
    set_method(realm, &promises, "access", 2, promise_access);
    set_method(realm, &promises, "chmod", 2, promise_chmod);
    set_method(realm, &promises, "symlink", 3, promise_symlink);
    set_method(realm, &promises, "readlink", 1, promise_readlink);
    set_method(realm, &promises, "link", 2, promise_link);
    set_method(realm, &promises, "truncate", 2, promise_truncate);
    set_method(realm, &promises, "open", 3, promise_open);
    promises
}

fn path_argument(realm: &mut Realm, arguments: &[JsValue]) -> JsResult<String> {
    string_argument(realm, arguments, 0)
}

fn option(realm: &mut Realm, value: JsValue, name: &str) -> JsResult<Option<JsValue>> {
    let JsValue::Object(object) = value else {
        return Ok(None);
    };
    let key = PropKey::from(name);
    let value = crate::vm::get_value_property(realm, &JsValue::Object(object), &key)?;
    if value.is_undefined() {
        Ok(None)
    } else {
        Ok(Some(value))
    }
}

fn encoding(realm: &mut Realm, arguments: &[JsValue], index: usize) -> JsResult<Option<String>> {
    match argument(arguments, index) {
        JsValue::String(encoding) => Ok(Some(encoding.to_string())),
        value @ JsValue::Object(_) => {
            if let Some(encoding) = option(realm, value, "encoding")?
                && !encoding.is_nullish()
            {
                return Ok(Some(crate::vm::to_string(realm, encoding)?));
            }
            Ok(None)
        }
        _ => Ok(None),
    }
}

fn flag(realm: &mut Realm, arguments: &[JsValue], index: usize, name: &str) -> JsResult<bool> {
    match option(realm, argument(arguments, index), name)? {
        Some(value) => Ok(crate::vm::to_boolean(&value)),
        None => Ok(false),
    }
}

fn mode_argument(
    realm: &mut Realm,
    arguments: &[JsValue],
    index: usize,
    default: u32,
) -> JsResult<u32> {
    match argument(arguments, index) {
        JsValue::Undefined | JsValue::Null => Ok(default),
        JsValue::Object(_) => {
            if let Some(value) = option(realm, argument(arguments, index), "mode")? {
                if value.is_nullish() {
                    Ok(default)
                } else {
                    Ok(crate::vm::to_number(realm, value)? as u32)
                }
            } else {
                Ok(default)
            }
        }
        value => Ok(crate::vm::to_number(realm, value)? as u32),
    }
}

fn error_details(error: &std::io::Error) -> (&'static str, &'static str) {
    match error.kind() {
        ErrorKind::NotFound => ("ENOENT", "no such file or directory"),
        ErrorKind::PermissionDenied => ("EACCES", "permission denied"),
        ErrorKind::AlreadyExists => ("EEXIST", "file already exists"),
        ErrorKind::InvalidInput => ("EINVAL", "invalid argument"),
        ErrorKind::DirectoryNotEmpty => ("ENOTEMPTY", "directory not empty"),
        _ => ("EIO", "input/output error"),
    }
}

fn fs_error(realm: &Realm, error: std::io::Error, path: &str, prefix: Option<&str>) -> JsValue {
    let (code, phrase) = error_details(&error);
    let message = match prefix {
        Some(prefix) => format!("{prefix}. {phrase} ({error})"),
        None => format!("{code}: {phrase}, '{path}' ({error})"),
    };
    let value = realm.error_object("Error", &message);
    if let JsValue::Object(object) = &value {
        let mut data = object.borrow_mut();
        data.define("code", Property::data(JsValue::string(code)));
        data.define("path", Property::data(JsValue::string(path)));
    }
    value
}

fn output_string(
    realm: &mut Realm,
    bytes: &[u8],
    encoding: &str,
) -> JsResult<JsValue> {
    if let Some(normalized) = text::normalize_node_encoding(encoding) {
        let result = match normalized {
            "base64" => text::base64_encode(bytes),
            "base64url" => text::base64_encode(bytes)
                .replace('+', "-")
                .replace('/', "_")
                .trim_end_matches('=')
                .to_string(),
            "hex" => text::encode_hex(bytes),
            other => text::decode_bytes(bytes, other, false)
                .map_err(|message| realm.type_error(message))?,
        };
        return Ok(JsValue::string(result));
    }
    if let Some(normalized) = text::normalize_encoding(encoding) {
        let result = text::decode_bytes(bytes, normalized, false)
            .map_err(|message| realm.type_error(message))?;
        return Ok(JsValue::string(result));
    }
    Err(realm.type_error(format!("Unknown encoding: {encoding}")))
}

fn read_file_bytes(realm: &Realm, path: &str) -> JsResult<Vec<u8>> {
    std::fs::read(path).map_err(|error| fs_error(realm, error, path, Some(&format!("Can't read \"{path}\""))))
}

fn read_file_sync(realm: &mut Realm, _this: &JsValue, arguments: &[JsValue]) -> JsResult<JsValue> {
    let path = path_argument(realm, arguments)?;
    let bytes = read_file_bytes(realm, &path)?;
    if let Some(encoding) = encoding(realm, arguments, 1)? {
        output_string(realm, &bytes, &encoding)
    } else {
        Ok(shared::buffer_value(realm, bytes))
    }
}

fn value_to_bytes(
    realm: &mut Realm,
    value: JsValue,
    arguments: &[JsValue],
) -> JsResult<Vec<u8>> {
    if let JsValue::String(text_value) = &value {
        let encoding = match encoding(realm, arguments, 2)? {
            Some(encoding) => encoding,
            None => "utf-8".to_string(),
        };
        let normalized = text::normalize_node_encoding(&encoding)
            .or_else(|| text::normalize_encoding(&encoding))
            .ok_or_else(|| realm.type_error(format!("Unknown encoding: {encoding}")))?;
        return text::encode_string(text_value.as_str(), normalized)
            .map_err(|message| realm.type_error(message));
    }
    shared::bytes_from_value(realm, value)
}

fn write_file_sync(realm: &mut Realm, _this: &JsValue, arguments: &[JsValue]) -> JsResult<JsValue> {
    let path = path_argument(realm, arguments)?;
    let bytes = value_to_bytes(realm, argument(arguments, 1), arguments)?;
    std::fs::write(&path, bytes).map_err(|error| {
        fs_error(realm, error, &path, Some(&format!("Can't write \"{path}\"")))
    })?;
    let mode = if matches!(argument(arguments, 2), JsValue::String(_)) {
        0o666
    } else {
        mode_argument(realm, arguments, 2, 0o666)?
    };
    set_mode_if_needed(&path, mode);
    Ok(JsValue::Undefined)
}

fn set_mode_if_needed(path: &str, mode: u32) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Ok(metadata) = std::fs::metadata(path) {
            let mut permissions = metadata.permissions();
            permissions.set_mode(mode);
            let _ = std::fs::set_permissions(path, permissions);
        }
    }
    #[cfg(not(unix))]
    {
        let _ = (path, mode);
    }
}

fn append_file_sync(
    realm: &mut Realm,
    _this: &JsValue,
    arguments: &[JsValue],
) -> JsResult<JsValue> {
    use std::io::Write;
    let path = path_argument(realm, arguments)?;
    let bytes = value_to_bytes(realm, argument(arguments, 1), arguments)?;
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .map_err(|error| {
            fs_error(realm, error, &path, Some(&format!("Can't write \"{path}\"")))
        })?;
    file.write_all(&bytes).map_err(|error| {
        fs_error(realm, error, &path, Some(&format!("Can't write \"{path}\"")))
    })?;
    Ok(JsValue::Undefined)
}

fn exists_sync(realm: &mut Realm, _this: &JsValue, arguments: &[JsValue]) -> JsResult<JsValue> {
    let Ok(path) = path_argument(realm, arguments) else {
        return Ok(JsValue::Bool(false));
    };
    Ok(JsValue::Bool(Path::new(&path).exists()))
}

fn normalize_root(path: &str) -> String {
    let mut root = path.to_string();
    #[cfg(windows)]
    {
        while root.len() > 3
            && (root.ends_with('/') || root.ends_with('\\'))
        {
            root.pop();
        }
        if root.len() > 1 && root.ends_with(['/', '\\']) && !root.ends_with(":\\") && !root.ends_with(":/") {
            root.pop();
        }
    }
    #[cfg(not(windows))]
    {
        while root.len() > 1 && root.ends_with('/') {
            root.pop();
        }
    }
    root
}

struct RawDirent {
    name: String,
    metadata: Metadata,
}

fn collect_dirents(
    realm: &Realm,
    dir: &Path,
    relative: &Path,
    recursive: bool,
    output: &mut Vec<RawDirent>,
) -> JsResult<()> {
    let entries = std::fs::read_dir(dir).map_err(|error| {
        fs_error(
            realm,
            error,
            &dir.to_string_lossy(),
            Some(&format!("Can't read dir \"{}\"", dir.to_string_lossy())),
        )
    })?;
    for entry in entries {
        let entry = entry.map_err(|error| {
            fs_error(
                realm,
                error,
                &dir.to_string_lossy(),
                Some(&format!("Can't read dir \"{}\"", dir.to_string_lossy())),
            )
        })?;
        let path = entry.path();
        let metadata = std::fs::symlink_metadata(&path).map_err(|error| {
            fs_error(
                realm,
                error,
                &path.to_string_lossy(),
                Some(&format!("Can't stat \"{}\"", path.to_string_lossy())),
            )
        })?;
        let child_relative = relative.join(entry.file_name());
        let name = child_relative.to_string_lossy().into_owned();
        let is_dir = metadata.is_dir();
        output.push(RawDirent {
            name,
            metadata,
        });
        if recursive && is_dir {
            collect_dirents(realm, &path, &child_relative, recursive, output)?;
        }
    }
    Ok(())
}

fn readdir_sync(realm: &mut Realm, _this: &JsValue, arguments: &[JsValue]) -> JsResult<JsValue> {
    let path = path_argument(realm, arguments)?;
    let root = normalize_root(&path);
    let with_types = flag(realm, arguments, 1, "withFileTypes")?;
    let recursive = flag(realm, arguments, 1, "recursive")?;
    let mut raw = Vec::new();
    collect_dirents(realm, Path::new(&root), Path::new(""), recursive, &mut raw)?;
    raw.sort_by(|left, right| left.name.cmp(&right.name));
    let mut values = Vec::with_capacity(raw.len());
    for entry in raw {
        if with_types {
            values.push(JsValue::Object(dirent_value(realm, &entry, &root)));
        } else {
            values.push(JsValue::string(entry.name));
        }
    }
    Ok(JsValue::Object(realm.array(values)))
}

fn method_bool(value: bool) -> impl Fn(&mut Realm, &JsValue, &[JsValue]) -> JsResult<JsValue> {
    move |_realm, _this, _arguments| Ok(JsValue::Bool(value))
}

fn dirent_value(realm: &mut Realm, entry: &RawDirent, root: &str) -> ObjRef {
    let object = realm.object();
    set(&object, "name", JsValue::string(entry.name.clone()));
    set(&object, "parentPath", JsValue::string(root.to_string()));
    let metadata = &entry.metadata;
    set_method(realm, &object, "isFile", 0, method_bool(metadata.is_file()));
    set_method(
        realm,
        &object,
        "isDirectory",
        0,
        method_bool(metadata.is_dir()),
    );
    set_method(
        realm,
        &object,
        "isSymbolicLink",
        0,
        method_bool(metadata.file_type().is_symlink()),
    );
    set_method(
        realm,
        &object,
        "isFIFO",
        0,
        method_bool(file_type_ext_fifo(metadata)),
    );
    set_method(
        realm,
        &object,
        "isBlockDevice",
        0,
        method_bool(file_type_ext_block(metadata)),
    );
    set_method(
        realm,
        &object,
        "isCharacterDevice",
        0,
        method_bool(file_type_ext_char(metadata)),
    );
    set_method(
        realm,
        &object,
        "isSocket",
        0,
        method_bool(file_type_ext_socket(metadata)),
    );
    object
}

#[cfg(unix)]
fn file_type_ext_fifo(metadata: &Metadata) -> bool {
    use std::os::unix::fs::FileTypeExt;
    metadata.file_type().is_fifo()
}
#[cfg(not(unix))]
fn file_type_ext_fifo(_metadata: &Metadata) -> bool {
    false
}
#[cfg(unix)]
fn file_type_ext_block(metadata: &Metadata) -> bool {
    use std::os::unix::fs::FileTypeExt;
    metadata.file_type().is_block_device()
}
#[cfg(not(unix))]
fn file_type_ext_block(_metadata: &Metadata) -> bool {
    false
}
#[cfg(unix)]
fn file_type_ext_char(metadata: &Metadata) -> bool {
    use std::os::unix::fs::FileTypeExt;
    metadata.file_type().is_char_device()
}
#[cfg(not(unix))]
fn file_type_ext_char(_metadata: &Metadata) -> bool {
    false
}
#[cfg(unix)]
fn file_type_ext_socket(metadata: &Metadata) -> bool {
    use std::os::unix::fs::FileTypeExt;
    metadata.file_type().is_socket()
}
#[cfg(not(unix))]
fn file_type_ext_socket(_metadata: &Metadata) -> bool {
    false
}

fn resolve_fs_path(path: &str) -> String {
    let input = Path::new(path);
    let absolute = if input.is_absolute() {
        input.to_path_buf()
    } else {
        std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
            .join(input)
    };
    let mut result = PathBuf::new();
    for component in absolute.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                if !result.pop() {
                    result.push(component.as_os_str());
                }
            }
            _ => result.push(component.as_os_str()),
        }
    }
    result.to_string_lossy().into_owned()
}

fn mkdir_sync(realm: &mut Realm, _this: &JsValue, arguments: &[JsValue]) -> JsResult<JsValue> {
    let path = path_argument(realm, arguments)?;
    let recursive = flag(realm, arguments, 1, "recursive")?;
    let mode = mode_argument(realm, arguments, 1, 0o777)?;
    let resolved = resolve_fs_path(&path);
    let result = if recursive {
        std::fs::create_dir_all(&resolved)
    } else {
        std::fs::create_dir(&resolved)
    };
    result.map_err(|error| {
        fs_error(
            realm,
            error,
            &resolved,
            Some(&format!("Can't create dir \"{resolved}\"")),
        )
    })?;
    set_mode_if_needed(&resolved, mode);
    Ok(JsValue::string(resolved))
}

fn random_chars(length: usize) -> String {
    const CHARS: &[u8] = b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";
    let mut state = std::time::SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos() as u64)
        .unwrap_or(0)
        ^ ((std::process::id() as u64) << 17);
    let mut out = String::with_capacity(length);
    for _ in 0..length {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        out.push(CHARS[(state as usize) % CHARS.len()] as char);
    }
    out
}

fn mkdtemp_sync(realm: &mut Realm, _this: &JsValue, arguments: &[JsValue]) -> JsResult<JsValue> {
    let prefix = path_argument(realm, arguments)?;
    for _ in 0..1000 {
        let path = format!("{prefix}{}", random_chars(6));
        match std::fs::create_dir_all(&path) {
            Ok(()) => return Ok(JsValue::string(path)),
            Err(error) if error.kind() == ErrorKind::AlreadyExists => continue,
            Err(error) => {
                return Err(fs_error(
                    realm,
                    error,
                    &path,
                    Some(&format!("Can't create dir \"{path}\"")),
                ));
            }
        }
    }
    Err(fs_error(
        realm,
        std::io::Error::from(ErrorKind::AlreadyExists),
        &prefix,
        Some(&format!("Can't create dir \"{prefix}\"")),
    ))
}

fn rm_sync(realm: &mut Realm, _this: &JsValue, arguments: &[JsValue]) -> JsResult<JsValue> {
    let path = path_argument(realm, arguments)?;
    let recursive = flag(realm, arguments, 1, "recursive")?;
    let force = flag(realm, arguments, 1, "force")?;
    let result = (|| -> std::io::Result<()> {
        let metadata = std::fs::symlink_metadata(&path)?;
        if metadata.is_dir() {
            if recursive {
                std::fs::remove_dir_all(&path)
            } else {
                std::fs::remove_dir(&path)
            }
        } else {
            std::fs::remove_file(&path)
        }
    })();
    if let Err(error) = result
        && !force
    {
        return Err(fs_error(
            realm,
            error,
            &path,
            Some(&format!("Can't remove file \"{path}\"")),
        ));
    }
    Ok(JsValue::Undefined)
}

fn rmdir_sync(realm: &mut Realm, _this: &JsValue, arguments: &[JsValue]) -> JsResult<JsValue> {
    let path = path_argument(realm, arguments)?;
    let recursive = flag(realm, arguments, 1, "recursive")?;
    let result = if recursive {
        std::fs::remove_dir_all(&path)
    } else {
        std::fs::remove_dir(&path)
    };
    result.map_err(|error| {
        fs_error(
            realm,
            error,
            &path,
            Some(&format!("Can't remove dir \"{path}\"")),
        )
    })?;
    Ok(JsValue::Undefined)
}

fn unlink_sync(realm: &mut Realm, _this: &JsValue, arguments: &[JsValue]) -> JsResult<JsValue> {
    let path = path_argument(realm, arguments)?;
    std::fs::remove_file(&path).map_err(|error| {
        fs_error(
            realm,
            error,
            &path,
            Some(&format!("Can't remove file \"{path}\"")),
        )
    })?;
    Ok(JsValue::Undefined)
}

fn rename_sync(realm: &mut Realm, _this: &JsValue, arguments: &[JsValue]) -> JsResult<JsValue> {
    let from = string_argument(realm, arguments, 0)?;
    let to = string_argument(realm, arguments, 1)?;
    std::fs::rename(&from, &to).map_err(|error| {
        fs_error(
            realm,
            error,
            &from,
            Some(&format!("Can't rename \"{from}\" to \"{to}\"")),
        )
    })?;
    Ok(JsValue::Undefined)
}

fn copy_file_sync(realm: &mut Realm, _this: &JsValue, arguments: &[JsValue]) -> JsResult<JsValue> {
    let from = string_argument(realm, arguments, 0)?;
    let to = string_argument(realm, arguments, 1)?;
    std::fs::copy(&from, &to).map_err(|error| {
        fs_error(
            realm,
            error,
            &from,
            Some(&format!("Can't copy \"{from}\" to \"{to}\"")),
        )
    })?;
    Ok(JsValue::Undefined)
}

fn stat_sync(realm: &mut Realm, _this: &JsValue, arguments: &[JsValue]) -> JsResult<JsValue> {
    let path = path_argument(realm, arguments)?;
    let metadata = std::fs::metadata(&path).map_err(|error| {
        fs_error(
            realm,
            error,
            &path,
            Some(&format!("Can't stat \"{path}\"")),
        )
    })?;
    Ok(JsValue::Object(stats_object(realm, &metadata)))
}

fn lstat_sync(realm: &mut Realm, _this: &JsValue, arguments: &[JsValue]) -> JsResult<JsValue> {
    let path = path_argument(realm, arguments)?;
    let metadata = std::fs::symlink_metadata(&path).map_err(|error| {
        fs_error(
            realm,
            error,
            &path,
            Some(&format!("Can't lstat \"{path}\"")),
        )
    })?;
    Ok(JsValue::Object(stats_object(realm, &metadata)))
}

fn time_millis(time: std::io::Result<std::time::SystemTime>) -> f64 {
    time.ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map_or(0.0, |duration| duration.as_secs_f64() * 1000.0)
}

fn stats_object(realm: &mut Realm, metadata: &Metadata) -> ObjRef {
    let object = realm.object();
    let file_type = metadata.file_type();
    let mode = {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            metadata.permissions().mode()
        }
        #[cfg(not(unix))]
        {
            if metadata.is_dir() { 0o40777 } else { 0o100666 }
        }
    };
    set(&object, "dev", JsValue::number(0.0));
    set(&object, "ino", JsValue::number(0.0));
    set(&object, "mode", JsValue::number(mode as f64));
    set(&object, "nlink", JsValue::number(1.0));
    set(&object, "uid", JsValue::Int(0));
    set(&object, "gid", JsValue::Int(0));
    set(&object, "rdev", JsValue::number(0.0));
    set(&object, "size", JsValue::number(metadata.len() as f64));
    set(&object, "blksize", JsValue::number(4096.0));
    set(&object, "blocks", JsValue::number(0.0));
    let atime = time_millis(metadata.accessed());
    let mtime = time_millis(metadata.modified());
    let ctime = mtime;
    let birthtime = time_millis(metadata.created());
    set(&object, "atimeMs", JsValue::number(atime));
    set(&object, "mtimeMs", JsValue::number(mtime));
    set(&object, "ctimeMs", JsValue::number(ctime));
    set(&object, "birthtimeMs", JsValue::number(birthtime));
    set(&object, "atime", date_value(realm, atime));
    set(&object, "mtime", date_value(realm, mtime));
    set(&object, "ctime", date_value(realm, ctime));
    set(&object, "birthtime", date_value(realm, birthtime));
    let is_file = metadata.is_file();
    let is_dir = metadata.is_dir();
    let is_symlink = file_type.is_symlink();
    set_method(realm, &object, "isFile", 0, method_bool(is_file));
    set_method(realm, &object, "isDirectory", 0, method_bool(is_dir));
    set_method(realm, &object, "isDir", 0, method_bool(is_dir));
    set_method(
        realm,
        &object,
        "isSymbolicLink",
        0,
        method_bool(is_symlink),
    );
    set_method(realm, &object, "isSymlink", 0, method_bool(is_symlink));
    set_method(
        realm,
        &object,
        "isFIFO",
        0,
        method_bool(file_type_ext_fifo(metadata)),
    );
    set_method(
        realm,
        &object,
        "isBlockDevice",
        0,
        method_bool(file_type_ext_block(metadata)),
    );
    set_method(
        realm,
        &object,
        "isCharacterDevice",
        0,
        method_bool(file_type_ext_char(metadata)),
    );
    set_method(
        realm,
        &object,
        "isSocket",
        0,
        method_bool(file_type_ext_socket(metadata)),
    );
    object
}

fn date_value(realm: &mut Realm, millis: f64) -> JsValue {
    let date = realm.global_get("Date");
    crate::vm::construct_value(realm, date, &[JsValue::number(millis)])
        .unwrap_or(JsValue::Undefined)
}

fn realpath_sync(realm: &mut Realm, _this: &JsValue, arguments: &[JsValue]) -> JsResult<JsValue> {
    let path = path_argument(realm, arguments)?;
    let path = std::fs::canonicalize(&path).map_err(|error| {
        fs_error(
            realm,
            error,
            &path,
            Some(&format!("Can't realpath \"{path}\"")),
        )
    })?;
    Ok(JsValue::string(path.to_string_lossy().into_owned()))
}

fn access_sync(realm: &mut Realm, _this: &JsValue, arguments: &[JsValue]) -> JsResult<JsValue> {
    let path = path_argument(realm, arguments)?;
    let metadata = std::fs::metadata(&path).map_err(|error| {
        fs_error(
            realm,
            error,
            &path,
            Some(&format!("No such file or directory \"{path}\"")),
        )
    })?;
    let mode = match argument(arguments, 1) {
        JsValue::Undefined | JsValue::Null => F_OK,
        value => crate::vm::to_number(realm, value)? as i32,
    };
    let permissions = metadata.permissions();
    if mode & W_OK != 0 && permissions.readonly() {
        return Err(realm.error_object("Error", "Permission denied. File not writable"));
    }
    #[cfg(unix)]
    if mode & X_OK != 0 {
        use std::os::unix::fs::PermissionsExt;
        if permissions.mode() & 0o100 == 0 {
            return Err(realm.error_object("Error", "Permission denied. File not executable"));
        }
    }
    #[cfg(not(unix))]
    let _ = X_OK;
    Ok(JsValue::Undefined)
}

fn chmod_sync(realm: &mut Realm, _this: &JsValue, arguments: &[JsValue]) -> JsResult<JsValue> {
    let path = path_argument(realm, arguments)?;
    let mode = number_argument(realm, arguments, 1, 0.0)? as u32;
    let metadata = std::fs::metadata(&path).map_err(|error| {
        fs_error(
            realm,
            error,
            &path,
            Some(&format!("Can't chmod \"{path}\"")),
        )
    })?;
    let mut permissions = metadata.permissions();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        permissions.set_mode(mode);
    }
    #[cfg(not(unix))]
    {
        permissions.set_readonly(mode & 0o200 == 0);
    }
    std::fs::set_permissions(&path, permissions).map_err(|error| {
        fs_error(
            realm,
            error,
            &path,
            Some(&format!("Can't chmod \"{path}\"")),
        )
    })?;
    Ok(JsValue::Undefined)
}

fn symlink_sync(realm: &mut Realm, _this: &JsValue, arguments: &[JsValue]) -> JsResult<JsValue> {
    let target = string_argument(realm, arguments, 0)?;
    let path = string_argument(realm, arguments, 1)?;
    let type_value = match arguments.get(2) {
        Some(JsValue::String(kind)) => Some(kind.to_string()),
        _ => None,
    };
    let result = symlink_platform(&target, &path, type_value.as_deref());
    result.map_err(|error| {
        fs_error(
            realm,
            error,
            &path,
            Some(&format!("Can't create symlink \"{path}\"")),
        )
    })?;
    Ok(JsValue::Undefined)
}

fn symlink_platform(target: &str, path: &str, type_value: Option<&str>) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        let _ = type_value;
        std::os::unix::fs::symlink(target, path)
    }
    #[cfg(windows)]
    {
        let kind = match type_value {
            Some(kind @ ("file" | "dir" | "junction")) => kind,
            _ => {
                if std::fs::metadata(target).map(|m| m.is_dir()).unwrap_or(false) {
                    "dir"
                } else {
                    "file"
                }
            }
        };
        if kind == "dir" {
            std::os::windows::fs::symlink_dir(target, path)
        } else {
            std::os::windows::fs::symlink_file(target, path)
        }
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (target, path, type_value);
        Err(std::io::Error::new(
            ErrorKind::Unsupported,
            "symlinks are not supported",
        ))
    }
}

fn readlink_sync(realm: &mut Realm, _this: &JsValue, arguments: &[JsValue]) -> JsResult<JsValue> {
    let path = path_argument(realm, arguments)?;
    let target = std::fs::read_link(&path).map_err(|error| {
        fs_error(
            realm,
            error,
            &path,
            Some(&format!("Can't readlink \"{path}\"")),
        )
    })?;
    Ok(JsValue::string(target.to_string_lossy().into_owned()))
}

fn link_sync(realm: &mut Realm, _this: &JsValue, arguments: &[JsValue]) -> JsResult<JsValue> {
    let from = string_argument(realm, arguments, 0)?;
    let to = string_argument(realm, arguments, 1)?;
    std::fs::hard_link(&from, &to).map_err(|error| {
        fs_error(
            realm,
            error,
            &from,
            Some(&format!("Can't link \"{from}\" to \"{to}\"")),
        )
    })?;
    Ok(JsValue::Undefined)
}

fn truncate_sync(realm: &mut Realm, _this: &JsValue, arguments: &[JsValue]) -> JsResult<JsValue> {
    let path = path_argument(realm, arguments)?;
    let length = number_argument(realm, arguments, 1, 0.0)?.max(0.0) as u64;
    let file = std::fs::OpenOptions::new()
        .write(true)
        .open(&path)
        .map_err(|error| {
            fs_error(
                realm,
                error,
                &path,
                Some(&format!("Can't truncate \"{path}\"")),
            )
        })?;
    file.set_len(length).map_err(|error| {
        fs_error(
            realm,
            error,
            &path,
            Some(&format!("Can't truncate \"{path}\"")),
        )
    })?;
    Ok(JsValue::Undefined)
}

macro_rules! promise_wrapper {
    ($name:ident, $target:ident, $length:expr) => {
        fn $name(realm: &mut Realm, _this: &JsValue, arguments: &[JsValue]) -> JsResult<JsValue> {
            let this = JsValue::Undefined;
            let result = $target(realm, &this, arguments);
            super::promise_value(realm, result)
        }
    };
}

promise_wrapper!(promise_read_file, read_file_sync, 2);
promise_wrapper!(promise_write_file, write_file_sync, 3);
promise_wrapper!(promise_append_file, append_file_sync, 3);
promise_wrapper!(promise_readdir, readdir_sync, 2);
promise_wrapper!(promise_mkdir, mkdir_sync, 2);
promise_wrapper!(promise_mkdtemp, mkdtemp_sync, 2);
promise_wrapper!(promise_rm, rm_sync, 2);
promise_wrapper!(promise_rmdir, rmdir_sync, 2);
promise_wrapper!(promise_unlink, unlink_sync, 1);
promise_wrapper!(promise_rename, rename_sync, 2);
promise_wrapper!(promise_copy_file, copy_file_sync, 3);
promise_wrapper!(promise_stat, stat_sync, 2);
promise_wrapper!(promise_lstat, lstat_sync, 2);
promise_wrapper!(promise_realpath, realpath_sync, 2);
promise_wrapper!(promise_access, access_sync, 2);
promise_wrapper!(promise_chmod, chmod_sync, 2);
promise_wrapper!(promise_symlink, symlink_sync, 3);
promise_wrapper!(promise_readlink, readlink_sync, 1);
promise_wrapper!(promise_link, link_sync, 2);
promise_wrapper!(promise_truncate, truncate_sync, 2);
promise_wrapper!(promise_open, open_sync, 3);

// File handles ------------------------------------------------------------

thread_local! {
    static OPEN_FILES: std::cell::RefCell<std::collections::HashMap<u64, std::fs::File>> =
        std::cell::RefCell::new(std::collections::HashMap::new());
    static NEXT_FD: std::cell::Cell<u64> = const { std::cell::Cell::new(1) };
}

fn open_options(flags: &str) -> Option<std::fs::OpenOptions> {
    let mut options = std::fs::OpenOptions::new();
    match flags {
        "a" => {
            options.append(true).create(true);
        }
        "ax" => {
            options.append(true).create_new(true);
        }
        "a+" => {
            options.append(true).read(true).create(true);
        }
        "r" => {
            options.read(true);
        }
        "r+" => {
            options.read(true).write(true);
        }
        "w" => {
            options.write(true).create(true).truncate(true);
        }
        "wx" => {
            options.write(true).create_new(true);
        }
        "w+" => {
            options.write(true).read(true).create(true).truncate(true);
        }
        "wx+" => {
            options.write(true).read(true).create_new(true);
        }
        "rs" | "rs+" => {
            options.read(true);
            if flags == "rs+" {
                options.write(true);
            }
        }
        _ => return None,
    }
    Some(options)
}

fn file_id(realm: &Realm, this: &JsValue) -> JsResult<ObjRef> {
    let object = shared::require_this(realm, this, "FileHandle")?;
    if shared::get_hidden_number(&object, "file_id").is_none() {
        return Err(realm.type_error("Invalid FileHandle"));
    }
    Ok(object)
}

fn open_handle(realm: &mut Realm, path: &str, flags: &str, mode: u32) -> JsResult<JsValue> {
    #[allow(unused_mut)]
    let Some(mut options) = open_options(flags) else {
        return Err(realm.type_error(format!("Invalid flags '{flags}'")));
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(mode);
    }
    #[cfg(not(unix))]
    let _ = mode;
    let file = options.open(path).map_err(|error| {
        fs_error(
            realm,
            error,
            path,
            Some(&format!("Cannot open file \"{path}\"")),
        )
    })?;
    let id = NEXT_FD.with(|next| {
        let value = next.get();
        next.set(value + 1);
        value
    });
    OPEN_FILES.with(|files| {
        files.borrow_mut().insert(id, file);
    });
    let handle = realm.object();
    shared::set_hidden(&handle, "file_id", JsValue::number(id as f64));
    shared::set_hidden(&handle, "file_path", JsValue::string(path.to_string()));
    shared::set_property(&handle, "fd", JsValue::number(id as f64));
    shared::set_method(realm, &handle, "read", 4, file_read);
    shared::set_method(realm, &handle, "write", 4, file_write);
    shared::set_method(realm, &handle, "writeFile", 2, file_write_file);
    shared::set_method(realm, &handle, "readFile", 1, file_read_file);
    shared::set_method(realm, &handle, "close", 0, file_close);
    shared::set_method(realm, &handle, "stat", 0, file_stat);
    shared::set_method(realm, &handle, "sync", 0, file_sync);
    shared::set_method(realm, &handle, "datasync", 0, file_sync);
    shared::set_method(realm, &handle, "truncate", 1, file_truncate);
    shared::set_method(realm, &handle, "chmod", 1, file_chmod);
    Ok(JsValue::Object(handle))
}

fn open_sync(realm: &mut Realm, _this: &JsValue, arguments: &[JsValue]) -> JsResult<JsValue> {
    let path = path_argument(realm, arguments)?;
    let flags = match arguments.get(1) {
        Some(JsValue::String(flags)) => flags.to_string(),
        Some(JsValue::Undefined) | Some(JsValue::Null) | None => "r".to_string(),
        Some(value) => crate::vm::to_string(realm, value.clone())?,
    };
    let mode = mode_argument(realm, arguments, 2, 0o666)?;
    open_handle(realm, &path, &flags, mode)
}

fn resolved_promise(realm: &mut Realm, value: JsValue) -> JsResult<JsValue> {
    let promise = realm.promise();
    crate::promise::resolve(realm, &promise, value)?;
    Ok(JsValue::Object(promise))
}

fn normalize_length_offset(realm: &mut Realm, arguments: &[JsValue], index: usize, default: usize) -> JsResult<usize> {
    match arguments.get(index) {
        None | Some(JsValue::Undefined) | Some(JsValue::Null) => Ok(default),
        Some(value) => {
            let number = crate::vm::to_number(realm, value.clone())?;
            if number.is_nan() || number < 0.0 {
                Ok(default)
            } else {
                Ok(number.trunc() as usize)
            }
        }
    }
}

fn option_number(
    realm: &mut Realm,
    object: &JsValue,
    name: &str,
) -> JsResult<Option<f64>> {
    let value = crate::vm::get_value_property(
        realm,
        object,
        &PropKey::from(name),
    )?;
    if value.is_undefined() || value.is_null() {
        Ok(None)
    } else {
        Ok(Some(crate::vm::to_number(realm, value)?))
    }
}

fn is_plain_options(value: &JsValue) -> bool {
    let JsValue::Object(object) = value else {
        return false;
    };
    let data = object.borrow();
    !matches!(data.kind, ObjectKind::TypedArray(_) | ObjectKind::DataView(_) | ObjectKind::ArrayBuffer(_))
}

struct ViewInfo {
    object: ObjRef,
    bytes: crate::object::ByteBuffer,
    byte_offset: usize,
    length: usize,
}

fn view_info(realm: &Realm, value: &JsValue) -> JsResult<Option<ViewInfo>> {
    let JsValue::Object(object) = value else {
        return Ok(None);
    };
    let data = object.borrow();
    match &data.kind {
        ObjectKind::TypedArray(array)
            if matches!(
                array.kind,
                crate::object::TypedArrayKind::Uint8
                    | crate::object::TypedArrayKind::Uint8Clamped
            ) =>
        {
            Ok(Some(ViewInfo {
                object: object.clone(),
                bytes: array.bytes.clone(),
                byte_offset: array.byte_offset,
                length: array.byte_length(),
            }))
        }
        ObjectKind::TypedArray(_) => Err(realm.type_error(
            "The buffer argument must be a Buffer or Uint8Array",
        )),
        _ => Ok(None),
    }
}

fn validate_length_offset(
    realm: &Realm,
    length: usize,
    offset: usize,
    buffer_length: usize,
) -> JsResult<()> {
    if offset > buffer_length {
        return Err(realm.range_error(format!(
            "offset ({offset}) <= {buffer_length}"
        )));
    }
    if length > buffer_length - offset {
        return Err(realm.range_error(format!(
            "length ({length}) <= {}",
            buffer_length - offset
        )));
    }
    Ok(())
}

fn file_read(realm: &mut Realm, this: &JsValue, arguments: &[JsValue]) -> JsResult<JsValue> {
    use std::io::{Read, Seek, SeekFrom};
    let handle = file_id(realm, this)?;
    let id = shared::get_hidden_number(&handle, "file_id").unwrap_or(0.0) as u64;
    let first = crate::builtins::arg(arguments, 0);
    let second = crate::builtins::arg(arguments, 1);
    let mut offset = 0usize;
    let mut length: Option<usize> = None;
    let mut position: Option<u64> = None;
    let mut destination: Option<ViewInfo> = None;

    if first.is_object() {
        if let Some(view) = view_info(realm, &first)? {
            destination = Some(view);
        } else if is_plain_options(&first) {
            if let Some(buffer) = option_value(realm, &first, "buffer")? {
                destination = view_info(realm, &buffer)?;
            }
            if let Some(value) = option_number(realm, &first, "offset")? {
                offset = value.max(0.0) as usize;
            }
            if let Some(value) = option_number(realm, &first, "length")? {
                length = Some(value.max(0.0) as usize);
            }
            if let Some(value) = option_number(realm, &first, "position")? {
                position = (value >= 0.0).then_some(value as u64);
            }
        }
    }
    if second.is_object() && is_plain_options(&second) {
        if destination.is_none()
            && let Some(buffer) = option_value(realm, &second, "buffer")?
        {
            destination = view_info(realm, &buffer)?;
        }
        if let Some(value) = option_number(realm, &second, "offset")? {
            offset = value.max(0.0) as usize;
        }
        if let Some(value) = option_number(realm, &second, "length")? {
            length = Some(value.max(0.0) as usize);
        }
        if let Some(value) = option_number(realm, &second, "position")? {
            position = (value >= 0.0).then_some(value as u64);
        }
    } else if second.as_number().is_some() {
        offset = second.as_number().unwrap_or(0.0).max(0.0) as usize;
        if let Some(value) = arguments.get(2).and_then(|value| value.as_number()) {
            length = Some(value.max(0.0) as usize);
        }
        if let Some(value) = arguments.get(3).and_then(|value| value.as_number()) {
            position = (value >= 0.0).then_some(value as u64);
        }
    }

    let destination = match destination {
        Some(view) => view,
        None => {
            let value = shared::buffer_value(realm, vec![0u8; 16 * 1024]);
            view_info(realm, &value)?
                .ok_or_else(|| realm.type_error("Invalid read buffer"))?
        }
    };
    let view_len = destination.length;
    let length = length.unwrap_or_else(|| view_len.saturating_sub(offset));
    validate_length_offset(realm, length, offset, view_len)?;

    let mut temp = vec![0u8; length];
    let outcome = (|| -> std::io::Result<usize> {
        let mut files = OPEN_FILES.with(|files| files.borrow_mut().remove(&id));
        let Some(file) = files.as_mut() else {
            return Err(std::io::Error::new(ErrorKind::InvalidInput, "File handle is closed"));
        };
        let result = (|| -> std::io::Result<usize> {
            let cursor = if position.is_some() {
                Some(file.stream_position()?)
            } else {
                None
            };
            if let Some(position) = position {
                file.seek(SeekFrom::Start(position))?;
            }
            let count = file.read(&mut temp)?;
            if let Some(cursor) = cursor {
                file.seek(SeekFrom::Start(cursor))?;
            }
            Ok(count)
        })();
        if let Some(file) = files.take() {
            OPEN_FILES.with(|all| {
                all.borrow_mut().insert(id, file);
            });
        }
        result
    })();
    let count = match outcome {
        Ok(count) => count,
        Err(error) => {
            let error = fs_error(realm, error, "", None);
            let promise = realm.promise();
            crate::promise::reject(realm, &promise, error)?;
            return Ok(JsValue::Object(promise));
        }
    };
    if length > 0 {
        let mut bytes = destination.bytes.borrow_mut();
        let start = destination.byte_offset + offset;
        if start + length <= bytes.len() {
            bytes[start..start + length].copy_from_slice(&temp);
        }
    }
    let result_obj = realm.object();
    shared::set_property(&result_obj, "bytesRead", JsValue::number(count as f64));
    shared::set_property(
        &result_obj,
        "buffer",
        JsValue::Object(destination.object),
    );
    resolved_promise(realm, JsValue::Object(result_obj))
}

fn option_value(
    realm: &mut Realm,
    object: &JsValue,
    name: &str,
) -> JsResult<Option<JsValue>> {
    let value = crate::vm::get_value_property(realm, object, &PropKey::from(name))?;
    if value.is_undefined() || value.is_null() {
        Ok(None)
    } else {
        Ok(Some(value))
    }
}

fn file_write(realm: &mut Realm, this: &JsValue, arguments: &[JsValue]) -> JsResult<JsValue> {
    use std::io::{Seek, SeekFrom, Write};
    let handle = file_id(realm, this)?;
    let id = shared::get_hidden_number(&handle, "file_id").unwrap_or(0.0) as u64;
    let value = crate::builtins::arg(arguments, 0);
    let is_string = matches!(value, JsValue::String(_));
    let second = crate::builtins::arg(arguments, 1);
    let third = crate::builtins::arg(arguments, 2);
    let fourth = crate::builtins::arg(arguments, 3);
    let mut offset = 0usize;
    let mut length: Option<usize> = None;
    let mut position: Option<u64> = None;
    let mut encoding = "utf-8".to_string();

    if second.is_object() && is_plain_options(&second) {
        if let Some(value) = option_number(realm, &second, "offset")? {
            offset = value.max(0.0) as usize;
        }
        if let Some(value) = option_number(realm, &second, "length")? {
            length = Some(value.max(0.0) as usize);
        }
        if let Some(value) = option_number(realm, &second, "position")? {
            position = (value >= 0.0).then_some(value as u64);
        }
        if let Some(value) = option_value(realm, &second, "encoding")? {
            encoding = crate::vm::to_string(realm, value)?;
        }
    } else if is_string {
        if let Some(position_number) = second.as_number() {
            position = (position_number >= 0.0).then_some(position_number as u64);
        }
        if let JsValue::String(enc) = &third {
            encoding = enc.to_string();
        }
        if let Some(position_number) = fourth.as_number() {
            position = (position_number >= 0.0).then_some(position_number as u64);
        }
        if let JsValue::String(enc) = &second {
            encoding = enc.to_string();
        }
    } else {
        if let Some(value) = second.as_number() {
            offset = value.max(0.0) as usize;
        }
        if let Some(value) = third.as_number() {
            length = Some(value.max(0.0) as usize);
        }
        if let Some(value) = fourth.as_number() {
            position = (value >= 0.0).then_some(value as u64);
        }
    }

    let raw = if let JsValue::String(text_value) = &value {
        let normalized = text::normalize_node_encoding(&encoding)
            .or_else(|| text::normalize_encoding(&encoding))
            .ok_or_else(|| realm.type_error(format!("Unknown encoding: {encoding}")))?;
        text::encode_string(text_value.as_str(), normalized)
            .map_err(|message| realm.type_error(message))?
    } else {
        shared::bytes_from_value(realm, value.clone())?
    };
    let length = length.unwrap_or_else(|| raw.len().saturating_sub(offset));
    validate_length_offset(realm, length, offset, raw.len())?;
    let data = raw[offset..offset + length].to_vec();
    let outcome = (|| -> std::io::Result<()> {
        let mut files = OPEN_FILES.with(|files| files.borrow_mut().remove(&id));
        let Some(file) = files.as_mut() else {
            return Err(std::io::Error::new(ErrorKind::InvalidInput, "File handle is closed"));
        };
        let result = (|| -> std::io::Result<()> {
            let cursor = if position.is_some() {
                Some(file.stream_position()?)
            } else {
                None
            };
            if let Some(position) = position {
                file.seek(SeekFrom::Start(position))?;
            }
            file.write_all(&data)?;
            if let Some(cursor) = cursor {
                file.seek(SeekFrom::Start(cursor))?;
            }
            Ok(())
        })();
        if let Some(file) = files.take() {
            OPEN_FILES.with(|all| {
                all.borrow_mut().insert(id, file);
            });
        }
        result
    })();
    match outcome {
        Ok(()) => {
            let object = realm.object();
            shared::set_property(&object, "bytesWritten", JsValue::number(data.len() as f64));
            shared::set_property(&object, "buffer", value);
            resolved_promise(realm, JsValue::Object(object))
        }
        Err(error) => {
            let error = fs_error(realm, error, "", None);
            let promise = realm.promise();
            crate::promise::reject(realm, &promise, error)?;
            Ok(JsValue::Object(promise))
        }
    }
}

fn file_write_file(realm: &mut Realm, this: &JsValue, arguments: &[JsValue]) -> JsResult<JsValue> {
    use std::io::{Seek, SeekFrom, Write};
    let handle = file_id(realm, this)?;
    let id = shared::get_hidden_number(&handle, "file_id").unwrap_or(0.0) as u64;
    let data_value = crate::builtins::arg(arguments, 0);
    let mut encoding = "utf-8".to_string();
    match arguments.get(1) {
        Some(JsValue::String(enc)) => encoding = enc.to_string(),
        Some(value) if is_plain_options(value) => {
            if let Some(enc) = option_value(realm, value, "encoding")? {
                encoding = crate::vm::to_string(realm, enc)?;
            }
        }
        _ => {}
    }
    let data = if let JsValue::String(text_value) = &data_value {
        let normalized = text::normalize_node_encoding(&encoding)
            .or_else(|| text::normalize_encoding(&encoding))
            .ok_or_else(|| realm.type_error(format!("Unknown encoding: {encoding}")))?;
        text::encode_string(text_value.as_str(), normalized)
            .map_err(|message| realm.type_error(message))?
    } else {
        shared::bytes_from_value(realm, data_value)?
    };
    let outcome = (|| -> std::io::Result<()> {
        let mut files = OPEN_FILES.with(|files| files.borrow_mut().remove(&id));
        let Some(file) = files.as_mut() else {
            return Err(std::io::Error::new(ErrorKind::InvalidInput, "File handle is closed"));
        };
        let result = (|| -> std::io::Result<()> {
            file.set_len(0)?;
            file.seek(SeekFrom::Start(0))?;
            file.write_all(&data)
        })();
        if let Some(file) = files.take() {
            OPEN_FILES.with(|all| {
                all.borrow_mut().insert(id, file);
            });
        }
        result
    })();
    match outcome {
        Ok(()) => resolved_promise(realm, JsValue::Undefined),
        Err(error) => {
            let error = fs_error(realm, error, "", None);
            let promise = realm.promise();
            crate::promise::reject(realm, &promise, error)?;
            Ok(JsValue::Object(promise))
        }
    }
}

fn file_read_file(realm: &mut Realm, this: &JsValue, arguments: &[JsValue]) -> JsResult<JsValue> {
    use std::io::Read;
    let handle = file_id(realm, this)?;
    let id = shared::get_hidden_number(&handle, "file_id").unwrap_or(0.0) as u64;
    let encoding = match arguments.first() {
        Some(JsValue::String(encoding)) => Some(encoding.to_string()),
        _ => None,
    };
    let outcome = OPEN_FILES.with(|files| {
        let mut files = files.borrow_mut();
        let Some(file) = files.get_mut(&id) else {
            return Err(std::io::Error::new(ErrorKind::InvalidInput, "File handle is closed"));
        };
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes).map(|_| bytes)
    });
    match outcome {
        Ok(bytes) => {
            if let Some(encoding) = encoding {
                let value = match output_string(realm, &bytes, &encoding) {
                    Ok(value) => value,
                    Err(error) => {
                        let promise = realm.promise();
                        crate::promise::reject(realm, &promise, error)?;
                        return Ok(JsValue::Object(promise));
                    }
                };
                resolved_promise(realm, value)
            } else {
                let buffer = shared::buffer_value(realm, bytes);
                resolved_promise(realm, buffer)
            }
        }
        Err(error) => {
            let error = fs_error(realm, error, "", None);
            let promise = realm.promise();
            crate::promise::reject(realm, &promise, error)?;
            Ok(JsValue::Object(promise))
        }
    }
}

fn file_close(realm: &mut Realm, this: &JsValue, _arguments: &[JsValue]) -> JsResult<JsValue> {
    let handle = file_id(realm, this)?;
    let id = shared::get_hidden_number(&handle, "file_id").unwrap_or(0.0) as u64;
    OPEN_FILES.with(|files| {
        files.borrow_mut().remove(&id);
    });
    resolved_promise(realm, JsValue::Undefined)
}

fn file_stat(realm: &mut Realm, this: &JsValue, _arguments: &[JsValue]) -> JsResult<JsValue> {
    let handle = file_id(realm, this)?;
    let id = shared::get_hidden_number(&handle, "file_id").unwrap_or(0.0) as u64;
    let metadata = OPEN_FILES.with(|files| {
        let files = files.borrow();
        files.get(&id).and_then(|file| file.metadata().ok())
    });
    match metadata {
        Some(metadata) => {
            let stats = stats_object(realm, &metadata);
            resolved_promise(realm, JsValue::Object(stats))
        }
        None => {
            let error = realm.error_object("Error", "File handle is closed");
            let promise = realm.promise();
            crate::promise::reject(realm, &promise, error)?;
            Ok(JsValue::Object(promise))
        }
    }
}

fn file_sync(realm: &mut Realm, this: &JsValue, _arguments: &[JsValue]) -> JsResult<JsValue> {
    let handle = file_id(realm, this)?;
    let id = shared::get_hidden_number(&handle, "file_id").unwrap_or(0.0) as u64;
    let outcome = OPEN_FILES.with(|files| {
        let files = files.borrow();
        let Some(file) = files.get(&id) else {
            return Err(std::io::Error::new(ErrorKind::InvalidInput, "File handle is closed"));
        };
        file.sync_all()
    });
    match outcome {
        Ok(()) => resolved_promise(realm, JsValue::Undefined),
        Err(error) => {
            let error = fs_error(realm, error, "", None);
            let promise = realm.promise();
            crate::promise::reject(realm, &promise, error)?;
            Ok(JsValue::Object(promise))
        }
    }
}

fn file_truncate(realm: &mut Realm, this: &JsValue, arguments: &[JsValue]) -> JsResult<JsValue> {
    let handle = file_id(realm, this)?;
    let id = shared::get_hidden_number(&handle, "file_id").unwrap_or(0.0) as u64;
    let length = normalize_length_offset(realm, arguments, 0, 0)? as u64;
    let outcome = OPEN_FILES.with(|files| {
        let files = files.borrow();
        let Some(file) = files.get(&id) else {
            return Err(std::io::Error::new(ErrorKind::InvalidInput, "File handle is closed"));
        };
        file.set_len(length)
    });
    match outcome {
        Ok(()) => resolved_promise(realm, JsValue::Undefined),
        Err(error) => {
            let error = fs_error(realm, error, "", None);
            let promise = realm.promise();
            crate::promise::reject(realm, &promise, error)?;
            Ok(JsValue::Object(promise))
        }
    }
}

fn file_chmod(realm: &mut Realm, this: &JsValue, arguments: &[JsValue]) -> JsResult<JsValue> {
    let handle = file_id(realm, this)?;
    let path = shared::get_hidden_string(&handle, "file_path").unwrap_or_default();
    let mode = number_argument(realm, arguments, 0, 0.0)? as u32;
    let outcome = (|| -> JsResult<()> {
        chmod_sync(
            realm,
            &JsValue::Undefined,
            &[JsValue::string(path), JsValue::number(mode as f64)],
        )?;
        Ok(())
    })();
    match outcome {
        Ok(()) => resolved_promise(realm, JsValue::Undefined),
        Err(error) => {
            let promise = realm.promise();
            crate::promise::reject(realm, &promise, error)?;
            Ok(JsValue::Object(promise))
        }
    }
}
