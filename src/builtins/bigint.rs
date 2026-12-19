use super::*;
use crate::bigint::BigInt;
use crate::value::JsValue;

// QuickJS: JS_AddIntrinsicBigInt / js_bigint_* (quickjs.c).
pub fn install(realm: &mut Realm) {
    let prototype = realm.bigint_proto.clone();
    let constructor = install_constructor(realm, "BigInt", 1, bigint, &prototype);
    let target = constructor.as_object().unwrap().to_ref();
    define_method(realm, &target, "asIntN", 2, as_int_n);
    define_method(realm, &target, "asUintN", 2, as_uint_n);
    define_method(realm, &prototype, "toString", 0, to_string);
    define_method(realm, &prototype, "toLocaleString", 0, to_string);
    define_method(realm, &prototype, "valueOf", 0, value_of);
    let tag = realm.well_known_symbol("toStringTag");
    // The prototype's `Symbol.toStringTag` is a symbol-keyed data property.
    define_property_symbol(&prototype, tag, JsValue::string("BigInt"));
}

fn define_property_symbol(target: &ObjRef, symbol: u32, value: JsValue) {
    target.borrow_mut().define(
        PropKey::Symbol(symbol),
        Property::new(value, None, None, false, false, true),
    );
}

fn bigint(realm: &mut Realm, this: &JsValue, arguments: &[JsValue]) -> JsResult<JsValue> {
    if this.is_object() && !this.is_function() {
        return Err(realm.type_error("BigInt is not a constructor"));
    }
    let value = arg(arguments, 0);
    let value = match value {
        JsValue::BigInt(_) => return Ok(value),
        JsValue::Int(_) | JsValue::Float(_) => {
            let number = crate::vm::to_number(realm, value)?;
            if !number.is_finite() || number.fract() != 0.0 {
                return Err(realm.range_error("The number cannot be converted to a BigInt because it is not an integer"));
            }
            BigInt::from_f64(number).expect("integer number converts to BigInt")
        }
        JsValue::String(text) => string_to_bigint(realm, text.as_str())?,
        JsValue::Bool(flag) => BigInt::from_u64(u64::from(flag)),
        JsValue::Undefined | JsValue::Null => {
            return Err(realm.type_error("Cannot convert undefined or null to a BigInt"));
        }
        JsValue::Symbol(_) => {
            return Err(realm.type_error("Cannot convert a Symbol value to a BigInt"));
        }
        JsValue::Object(_) => {
            let primitive = crate::coerce::to_primitive_hint(realm, value, crate::coerce::Hint::Number)?;
            match primitive {
                JsValue::BigInt(_) => return Ok(primitive),
                JsValue::Bool(flag) => BigInt::from_u64(u64::from(flag)),
                JsValue::Int(_) | JsValue::Float(_) | JsValue::String(_) => {
                    return bigint(realm, &JsValue::Undefined, &[primitive]);
                }
                _ => {
                    return Err(realm.type_error("Cannot convert value to a BigInt"));
                }
            }
        }
    };
    Ok(JsValue::BigInt(value))
}

fn string_to_bigint(realm: &Realm, value: &str) -> JsResult<BigInt> {
    let text = crate::coerce::trim_ecma_whitespace(value);
    if text.is_empty() {
        return Ok(BigInt::zero());
    }
    let (negative, unsigned, signed) = match text.as_bytes()[0] {
        b'+' => (false, &text[1..], true),
        b'-' => (true, &text[1..], true),
        _ => (false, text, false),
    };
    if unsigned.is_empty() {
        return Err(realm.syntax_error("Cannot convert value to a BigInt"));
    }
    let parse = |raw: &str, radix: u32, signed: bool| -> Option<BigInt> {
        if raw.is_empty() || !raw.chars().all(|ch| ch.is_digit(radix)) {
            return None;
        }
        let value = BigInt::parse_radix(raw, radix)?;
        Some(if signed { value.neg() } else { value })
    };
    let parsed = if unsigned.len() > 2 {
        let prefix = &unsigned[..2];
        match prefix {
            "0x" | "0X" if !signed => parse(&unsigned[2..], 16, false),
            "0o" | "0O" if !signed => parse(&unsigned[2..], 8, false),
            "0b" | "0B" if !signed => parse(&unsigned[2..], 2, false),
            "0x" | "0X" | "0o" | "0O" | "0b" | "0B" => None,
            _ => parse(unsigned, 10, negative),
        }
    } else {
        parse(unsigned, 10, negative)
    };
    parsed.ok_or_else(|| realm.syntax_error("Cannot convert value to a BigInt"))
}

fn to_bigint(realm: &mut Realm, value: JsValue) -> JsResult<BigInt> {
    if let JsValue::BigInt(value) = value {
        return Ok(value);
    }
    if let Some(object) = value.as_object()
        && let ObjectKind::BoxedBigInt(value) = &object.to_ref().borrow().kind
    {
        return Ok(value.clone());
    }
    Err(realm.type_error("BigInt method called on incompatible receiver"))
}

fn as_int_n(realm: &mut Realm, _this: &JsValue, arguments: &[JsValue]) -> JsResult<JsValue> {
    let bits = to_bits(realm, arg(arguments, 0))?;
    let value = to_bigint(realm, arg(arguments, 1))?;
    Ok(JsValue::BigInt(value.as_int_n(bits)))
}

fn as_uint_n(realm: &mut Realm, _this: &JsValue, arguments: &[JsValue]) -> JsResult<JsValue> {
    let bits = to_bits(realm, arg(arguments, 0))?;
    let value = to_bigint(realm, arg(arguments, 1))?;
    Ok(JsValue::BigInt(value.as_uint_n(bits)))
}

fn to_bits(realm: &mut Realm, value: JsValue) -> JsResult<usize> {
    let number = crate::vm::to_number(realm, value)?;
    if number.is_nan() {
        return Ok(0);
    }
    if !number.is_finite() {
        return Err(realm.range_error("Invalid bits argument"));
    }
    let integer = number.trunc();
    if integer < 0.0 || integer > 9_007_199_254_740_991.0 {
        return Err(realm.range_error("Invalid bits argument"));
    }
    if integer > (1u64 << 30) as f64 {
        return Err(realm.range_error("BigInt is too large"));
    }
    Ok(integer as usize)
}

fn to_string(realm: &mut Realm, this: &JsValue, arguments: &[JsValue]) -> JsResult<JsValue> {
    let value = to_bigint(realm, this.clone())?;
    let radix = if arg(arguments, 0).is_undefined() {
        10.0
    } else {
        let number = crate::vm::to_number(realm, arg(arguments, 0))?;
        if !number.is_finite() {
            return Err(realm.range_error("Invalid radix"));
        }
        number.trunc()
    };
    if !(2.0..=36.0).contains(&radix) {
        return Err(realm.range_error("toString() radix argument must be between 2 and 36"));
    }
    Ok(JsValue::string(value.to_string_radix(radix as u32)))
}

fn value_of(realm: &mut Realm, this: &JsValue, _arguments: &[JsValue]) -> JsResult<JsValue> {
    Ok(JsValue::BigInt(to_bigint(realm, this.clone())?))
}
