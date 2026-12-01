//! A JSON Web Token as PyJWT 2.15 reads one: its three segments, its
//! header, its claims, its RS256 signature, and the times it holds.

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use ring::signature::{RSA_PKCS1_2048_8192_SHA256, RsaPublicKeyComponents};
use serde_json::{Map, Value};

use crate::python::is_space;

/// Why a token is refused: PyJWT's error, in a word.
pub(crate) type Refused = String;

/// A token's parts, as PyJWT's `_load` reads them.
pub(crate) struct Token<'a> {
    /// What the signature signs: the header's and the claims' segments.
    pub signing_input: &'a str,
    /// The header, a JSON object.
    pub header: Map<String, Value>,
    /// The claims, a JSON object.
    pub claims: Map<String, Value>,
    /// The signature's bytes.
    pub signature: Vec<u8>,
}

/// The token `text`, read as PyJWT reads one before any key is used: three
/// segments, each base64url as PyJWT accepts it, a header and claims that
/// are JSON objects, the header's `kid` a text, its `crit` and `b64` what
/// PyJWT supports.
pub(crate) fn read(text: &str) -> Result<Token<'_>, Refused> {
    let (signing_input, signature) = text.rsplit_once('.').ok_or("Not enough segments")?;
    let (header, claims) = signing_input.split_once('.').ok_or("Not enough segments")?;
    let header = object(&segment(header, "header")?, "header")?;
    validate_header(&header)?;
    let claims = object(&segment(claims, "payload")?, "payload")?;
    Ok(Token {
        signing_input,
        header,
        claims,
        signature: segment(signature, "crypto")?,
    })
}

/// A segment's bytes, as PyJWT's `_decode_base64url_segment` decodes it:
/// at most two `=` of padding, and those only where the segment's length
/// is a multiple of four; the base64url alphabet alone; and the bytes'
/// own writing, nothing in the last character's spare bits.
fn segment(written: &str, name: &str) -> Result<Vec<u8>, Refused> {
    let refused = || format!("Invalid {name} padding");
    let stripped = written.trim_end_matches('=');
    let padding = written.len() - stripped.len();
    if padding > 2 || (padding > 0 && !written.len().is_multiple_of(4)) {
        return Err(refused());
    }
    URL_SAFE_NO_PAD.decode(stripped).map_err(|_| refused())
}

/// The JSON object `bytes` hold, `name` naming them for a refusal.
fn object(bytes: &[u8], name: &str) -> Result<Map<String, Value>, Refused> {
    match serde_json::from_slice(bytes) {
        Ok(Value::Object(members)) => Ok(members),
        Ok(_) => Err(format!("Invalid {name} string: must be a json object")),
        Err(error) => Err(format!("Invalid {name} string: {error}")),
    }
}

/// PyJWT's `_validate_headers` and its `b64` rule: a `kid` that is a text;
/// a `crit` that lists only `b64`, present in the header; no `b64` of
/// false, whose detached payload no caller gives.
fn validate_header(header: &Map<String, Value>) -> Result<(), Refused> {
    if header.get("kid").is_some_and(|kid| !kid.is_string()) {
        return Err("Key ID header parameter must be a string".to_owned());
    }
    if let Some(crit) = header.get("crit") {
        let supported = |ext: &Value| ext == "b64" && header.contains_key("b64");
        match crit {
            Value::Array(exts) if !exts.is_empty() && exts.iter().all(supported) => {}
            Value::Null
            | Value::Bool(_)
            | Value::Number(_)
            | Value::String(_)
            | Value::Array(_)
            | Value::Object(_) => return Err("Invalid 'crit' header".to_owned()),
        }
    }
    if header.get("b64") == Some(&Value::Bool(false)) {
        return Err("a detached payload is required".to_owned());
    }
    Ok(())
}

/// Whether `token`'s signature is the RS256 signature of its signing input
/// by the RSA key `key`, a JWK, as PyJWT verifies it with the key
/// `PyJWK(key).key`: the header's `alg` must be `RS256`; the key's `kty`
/// `RSA`, its `alg`, where it writes one, an RSA algorithm's, and no
/// private member `d`.
pub(crate) fn signed_by(token: &Token<'_>, key: &Map<String, Value>) -> Result<(), Refused> {
    if token.header.get("alg").is_none_or(|alg| alg != "RS256") {
        return Err("The specified alg value is not allowed".to_owned());
    }
    if key.get("kty").is_none_or(|kty| kty != "RSA") {
        return Err("the key is no RSA key".to_owned());
    }
    let rsa_algorithm = |alg: &Value| {
        ["RS256", "RS384", "RS512", "PS256", "PS384", "PS512"]
            .iter()
            .any(|named| alg == *named)
    };
    match key.get("alg") {
        None | Some(Value::Null) => {}
        Some(Value::String(alg)) if alg.is_empty() => {}
        Some(alg) if rsa_algorithm(alg) => {}
        Some(_) => return Err("the key's algorithm is no RSA algorithm".to_owned()),
    }
    if key.contains_key("d") {
        return Err("the key is private".to_owned());
    }
    let n = unsigned(key.get("n"))?;
    let e = unsigned(key.get("e"))?;
    RsaPublicKeyComponents { n: &n, e: &e }
        .verify(
            &RSA_PKCS1_2048_8192_SHA256,
            token.signing_input.as_bytes(),
            &token.signature,
        )
        .map_err(|_| "Signature verification failed".to_owned())
}

/// The big-endian bytes of an unsigned integer a JWK writes in base64url,
/// without leading zeros.
fn unsigned(written: Option<&Value>) -> Result<Vec<u8>, Refused> {
    let Some(Value::String(written)) = written else {
        return Err("the key's integer is no text".to_owned());
    };
    let bytes = URL_SAFE_NO_PAD
        .decode(written.trim_end_matches('='))
        .map_err(|_| "the key's integer is no base64url".to_owned())?;
    let first = bytes
        .iter()
        .position(|byte| *byte != 0)
        .unwrap_or(bytes.len());
    Ok(bytes.into_iter().skip(first).collect())
}

/// PyJWT's checks of a verified token's claims at the instant `now`, its
/// `leeway` in seconds: `iat` and `nbf` no later than `now + leeway`, `exp`
/// later than `now - leeway`, each read with Python's `int`; `sub` and
/// `jti` texts. The audience and the issuer are not checked here.
pub(crate) fn validate_claims(
    claims: &Map<String, Value>,
    now: f64,
    leeway: f64,
) -> Result<(), Refused> {
    if let Some(iat) = claims.get("iat") {
        let iat = python_int(iat).ok_or("Issued At claim (iat) must be an integer.")?;
        if iat > now + leeway {
            return Err("The token is not yet valid (iat)".to_owned());
        }
    }
    if let Some(nbf) = claims.get("nbf") {
        let nbf = python_int(nbf).ok_or("Not Before claim (nbf) must be an integer.")?;
        if nbf > now + leeway {
            return Err("The token is not yet valid (nbf)".to_owned());
        }
    }
    if let Some(exp) = claims.get("exp") {
        let exp = python_int(exp).ok_or("Expiration Time claim (exp) must be an integer.")?;
        if exp <= now - leeway {
            return Err("Signature has expired".to_owned());
        }
    }
    for (claim, said) in [("sub", "Subject"), ("jti", "JWT ID")] {
        if claims.get(claim).is_some_and(|value| !value.is_string()) {
            return Err(format!("{said} must be a string"));
        }
    }
    Ok(())
}

/// Python's `int(value)` of a JSON value, as a float for comparison: a
/// boolean's 0 or 1, a number truncated toward zero (none for one past
/// the float's range), a text of decimal digits (ASCII), its sign, its
/// underscores between digits and its surrounding whitespace; none for
/// any other value.
fn python_int(value: &Value) -> Option<f64> {
    match value {
        Value::Bool(flag) => Some(f64::from(u8::from(*flag))),
        Value::Number(number) => number.as_f64().filter(|n| n.is_finite()).map(f64::trunc),
        Value::String(text) => int_of_text(text),
        Value::Null | Value::Array(_) | Value::Object(_) => None,
    }
}

/// Python's `int(text)` of a text of ASCII decimal digits.
fn int_of_text(text: &str) -> Option<f64> {
    let text = text.trim_matches(is_space);
    let (negative, digits) = match text.as_bytes().first() {
        Some(b'-') => (true, text.get(1..)?),
        Some(b'+') => (false, text.get(1..)?),
        _ => (false, text),
    };
    let well_formed = !digits.is_empty()
        && !digits.starts_with('_')
        && !digits.ends_with('_')
        && !digits.contains("__")
        && digits
            .bytes()
            .all(|byte| byte.is_ascii_digit() || byte == b'_');
    if !well_formed {
        return None;
    }
    let value: f64 = digits.replace('_', "").parse().ok()?;
    Some(if negative { -value } else { value })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_segment_is_read_as_pyjwt_reads_it() {
        assert_eq!(segment("e30", "header").unwrap(), b"{}");
        assert_eq!(segment("e30=", "header").unwrap(), b"{}");
        assert!(
            segment("e30==", "header").is_err(),
            "padding past the length"
        );
        assert!(segment("e31", "header").is_err(), "spare bits set");
        assert!(segment("e3!0", "header").is_err(), "outside the alphabet");
        assert!(segment("e", "header").is_err(), "one character left");
    }

    #[test]
    fn times_are_read_with_python_s_int() {
        assert_eq!(python_int(&json!(" 1_700 ")), Some(1700.0));
        assert_eq!(python_int(&json!("-12")), Some(-12.0));
        assert_eq!(python_int(&json!(-1.9)), Some(-1.0));
        assert_eq!(python_int(&json!(true)), Some(1.0));
        for refused in [
            json!("1.5"),
            json!("1__0"),
            json!("_1"),
            json!(""),
            json!(null),
        ] {
            assert_eq!(python_int(&refused), None, "{refused}");
        }
    }
}
