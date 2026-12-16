use serde::Serialize;
use serde_json::Value;

/// `value` as Python's `json.dumps(value, ensure_ascii=False)` writes it,
/// `", "` and `": "` between its members, the line separators a JSON string
/// keeps raw escaped (Python's `json_line`).
pub fn json_line(value: &Value) -> String {
    dumps(value)
        .replace('\u{2028}', "\\u2028")
        .replace('\u{2029}', "\\u2029")
        .replace('\u{85}', "\\u0085")
}

pub(super) fn dumps(value: &Value) -> String {
    let mut written = Vec::new();
    let mut serializer = serde_json::Serializer::with_formatter(&mut written, PythonFormatter);
    // Writing a JSON value to memory cannot fail.
    let _written = value.serialize(&mut serializer);
    String::from_utf8_lossy(&written).into_owned()
}

/// The separators of Python's `json.dumps`.
struct PythonFormatter;

impl serde_json::ser::Formatter for PythonFormatter {
    fn begin_array_value<W: ?Sized + std::io::Write>(
        &mut self,
        writer: &mut W,
        first: bool,
    ) -> std::io::Result<()> {
        if first {
            Ok(())
        } else {
            writer.write_all(b", ")
        }
    }

    fn begin_object_key<W: ?Sized + std::io::Write>(
        &mut self,
        writer: &mut W,
        first: bool,
    ) -> std::io::Result<()> {
        if first {
            Ok(())
        } else {
            writer.write_all(b", ")
        }
    }

    fn begin_object_value<W: ?Sized + std::io::Write>(
        &mut self,
        writer: &mut W,
    ) -> std::io::Result<()> {
        writer.write_all(b": ")
    }
}
