//! `url` module: WHATWG `URL`, `URLSearchParams` and utility helpers.

mod search_params;
mod url_class;

use crate::runtime::Realm;
use crate::value::{JsResult, JsValue};

use crate::modules::shared;

pub(crate) fn install(realm: &mut Realm) {
    search_params::install(realm);
    url_class::install(realm);
}

fn url_to_http_options(
    realm: &mut Realm,
    _this: &JsValue,
    arguments: &[JsValue],
) -> JsResult<JsValue> {
    url_class::to_http_options(realm, &crate::builtins::arg(arguments, 0))
}

fn domain_to_unicode(
    realm: &mut Realm,
    _this: &JsValue,
    arguments: &[JsValue],
) -> JsResult<JsValue> {
    let domain = crate::vm::to_string(realm, crate::builtins::arg(arguments, 0))?;
    Ok(JsValue::string(url_class::domain_to_unicode(&domain)))
}

fn domain_to_ascii(
    realm: &mut Realm,
    _this: &JsValue,
    arguments: &[JsValue],
) -> JsResult<JsValue> {
    let domain = crate::vm::to_string(realm, crate::builtins::arg(arguments, 0))?;
    Ok(JsValue::string(url_class::domain_to_ascii(&domain)))
}

fn file_url_to_path(
    realm: &mut Realm,
    _this: &JsValue,
    arguments: &[JsValue],
) -> JsResult<JsValue> {
    url_class::file_url_to_path(realm, arguments)
}

fn path_to_file_url(
    realm: &mut Realm,
    _this: &JsValue,
    arguments: &[JsValue],
) -> JsResult<JsValue> {
    url_class::path_to_file_url(realm, arguments)
}

fn format(
    realm: &mut Realm,
    _this: &JsValue,
    arguments: &[JsValue],
) -> JsResult<JsValue> {
    url_class::format_url(realm, arguments)
}

pub(crate) fn module(realm: &mut Realm) -> JsValue {
    let module = realm.object();
    shared::set_property(&module, "URL", realm.global_get("URL"));
    shared::set_property(
        &module,
        "URLSearchParams",
        realm.global_get("URLSearchParams"),
    );
    shared::set_method(realm, &module, "urlToHttpOptions", 1, url_to_http_options);
    shared::set_method(realm, &module, "domainToUnicode", 1, domain_to_unicode);
    shared::set_method(realm, &module, "domainToASCII", 1, domain_to_ascii);
    shared::set_method(realm, &module, "fileURLToPath", 1, file_url_to_path);
    shared::set_method(realm, &module, "pathToFileURL", 1, path_to_file_url);
    shared::set_method(realm, &module, "format", 2, format);
    JsValue::Object(module)
}
