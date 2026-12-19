use crate::runtime::Realm;
use crate::value::{JsResult, JsValue};

fn ansi_codes(format: &str) -> Option<(&'static str, &'static str)> {
    Some(match format {
        "reset" => ("\x1b[0m", "\x1b[0m"),
        "bold" => ("\x1b[1m", "\x1b[22m"),
        "dim" => ("\x1b[2m", "\x1b[22m"),
        "italic" => ("\x1b[3m", "\x1b[23m"),
        "underline" => ("\x1b[4m", "\x1b[24m"),
        "blink" => ("\x1b[5m", "\x1b[25m"),
        "inverse" => ("\x1b[7m", "\x1b[27m"),
        "hidden" => ("\x1b[8m", "\x1b[28m"),
        "strikethrough" => ("\x1b[9m", "\x1b[29m"),
        "doubleunderline" => ("\x1b[21m", "\x1b[24m"),
        "black" => ("\x1b[30m", "\x1b[39m"),
        "red" => ("\x1b[31m", "\x1b[39m"),
        "green" => ("\x1b[32m", "\x1b[39m"),
        "yellow" => ("\x1b[33m", "\x1b[39m"),
        "blue" => ("\x1b[34m", "\x1b[39m"),
        "magenta" => ("\x1b[35m", "\x1b[39m"),
        "cyan" => ("\x1b[36m", "\x1b[39m"),
        "white" => ("\x1b[37m", "\x1b[39m"),
        "gray" => ("\x1b[90m", "\x1b[39m"),
        "bgBlack" => ("\x1b[40m", "\x1b[49m"),
        "bgRed" => ("\x1b[41m", "\x1b[49m"),
        "bgGreen" => ("\x1b[42m", "\x1b[49m"),
        "bgYellow" => ("\x1b[43m", "\x1b[49m"),
        "bgBlue" => ("\x1b[44m", "\x1b[49m"),
        "bgMagenta" => ("\x1b[45m", "\x1b[49m"),
        "bgCyan" => ("\x1b[46m", "\x1b[49m"),
        "bgWhite" => ("\x1b[47m", "\x1b[49m"),
        "bgGray" => ("\x1b[100m", "\x1b[49m"),
        "redBright" => ("\x1b[91m", "\x1b[39m"),
        "greenBright" => ("\x1b[92m", "\x1b[39m"),
        "yellowBright" => ("\x1b[93m", "\x1b[39m"),
        "blueBright" => ("\x1b[94m", "\x1b[39m"),
        "magentaBright" => ("\x1b[95m", "\x1b[39m"),
        "cyanBright" => ("\x1b[96m", "\x1b[39m"),
        "whiteBright" => ("\x1b[97m", "\x1b[39m"),
        "bgRedBright" => ("\x1b[101m", "\x1b[49m"),
        "bgGreenBright" => ("\x1b[102m", "\x1b[49m"),
        "bgYellowBright" => ("\x1b[103m", "\x1b[49m"),
        "bgBlueBright" => ("\x1b[104m", "\x1b[49m"),
        "bgMagentaBright" => ("\x1b[105m", "\x1b[49m"),
        "bgCyanBright" => ("\x1b[106m", "\x1b[49m"),
        "bgWhiteBright" => ("\x1b[107m", "\x1b[49m"),
        "framed" => ("\x1b[51m", "\x1b[54m"),
        "overlined" => ("\x1b[53m", "\x1b[55m"),
        _ => return None,
    })
}

fn format_codes(realm: &mut Realm, value: &JsValue) -> JsResult<(&'static str, &'static str)> {
    let JsValue::String(text) = value else {
        return Err(realm.type_error(
            "The argument 'format' must be of type string or an array of strings",
        ));
    };
    ansi_codes(text.as_str()).ok_or_else(|| {
        realm.type_error(format!(
            "The argument 'format' must be a valid style. Received '{}'",
            text.as_str()
        ))
    })
}

pub(crate) fn style_text(
    realm: &mut Realm,
    _this: &JsValue,
    arguments: &[JsValue],
) -> JsResult<JsValue> {
    let format = crate::builtins::arg(arguments, 0);
    let text = crate::vm::to_string(realm, crate::builtins::arg(arguments, 1))?;
    let mut result = String::new();
    if let JsValue::Object(object) = &format
        && object.borrow().is_array()
    {
        let items = crate::vm::iterable_items(realm, format.clone())?;
        let mut closes = Vec::with_capacity(items.len());
        for item in &items {
            let (open, close) = format_codes(realm, item)?;
            result.push_str(open);
            closes.push(close);
        }
        result.push_str(&text);
        for close in closes.into_iter().rev() {
            result.push_str(close);
        }
    } else {
        let (open, close) = format_codes(realm, &format)?;
        result.push_str(open);
        result.push_str(&text);
        result.push_str(close);
    }
    Ok(JsValue::string(result))
}
