//! Reads what an ONNX file takes and gives back, without loading it: the file
//! is stepped through, and the weights, which are nearly all of it, are skipped.
//!
//! An ONNX file is a protocol buffer. Only the few fields named here are read.
//! Their numbers are from `onnx.proto`.

use std::collections::HashSet;
use std::fs::File;
use std::io::{self, BufReader, Read, Seek};
use std::path::Path;

/// The element type of 32-bit floats.
pub const FLOAT: u64 = 1;
/// No name is longer than this.
const LONGEST_NAME: u64 = 4096;
/// No tensor that a tagger takes or gives has more sides than this.
const MOST_SIDES: usize = 16;

/// One of the things a model takes or gives.
#[derive(Debug, Default, PartialEq)]
pub struct Value {
    pub name: String,
    /// The element type. `None` if it is not a tensor.
    pub element: Option<u64>,
    /// The length of each side, `None` where any length will do. `None` if the
    /// file does not say.
    pub shape: Option<Vec<Option<u64>>>,
}

#[derive(Debug, Default, PartialEq)]
pub struct Signature {
    /// What has to be given to it, so not its weights.
    pub inputs: Vec<Value>,
    pub outputs: Vec<Value>,
}

/// One field of a message.
enum Field {
    Number(u64),
    /// This many bytes follow.
    Bytes(u64),
    /// A fixed number of bytes, already skipped.
    Other,
}

struct Reader {
    input: BufReader<File>,
    at: u64,
}

fn not_onnx() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "not an ONNX file")
}

impl Reader {
    fn byte(&mut self) -> io::Result<u8> {
        let mut byte = [0];
        self.input.read_exact(&mut byte)?;
        self.at += 1;
        Ok(byte[0])
    }

    fn number(&mut self) -> io::Result<u64> {
        let mut number = 0;
        for shift in (0..64).step_by(7) {
            let byte = self.byte()?;
            number |= u64::from(byte & 0x7f) << shift;
            if byte < 0x80 {
                return Ok(number);
            }
        }
        Err(not_onnx())
    }

    fn skip(&mut self, length: u64) -> io::Result<()> {
        let by = i64::try_from(length).map_err(|_| not_onnx())?;
        self.input.seek_relative(by)?;
        self.at += length;
        Ok(())
    }

    /// The next field of the message that ends at `end`, with its number.
    fn field(&mut self, end: u64) -> io::Result<Option<(u64, Field)>> {
        if self.at >= end {
            return Ok(None);
        }
        let key = self.number()?;
        let field = match key & 7 {
            0 => Field::Number(self.number()?),
            1 => {
                self.skip(8)?;
                Field::Other
            }
            2 => {
                let length = self.number()?;
                if length > end.saturating_sub(self.at) {
                    return Err(not_onnx());
                }
                Field::Bytes(length)
            }
            5 => {
                self.skip(4)?;
                Field::Other
            }
            _ => return Err(not_onnx()),
        };
        if self.at > end || key >> 3 == 0 {
            return Err(not_onnx());
        }
        Ok(Some((key >> 3, field)))
    }

    /// Calls `each` with every field of the message of `length` bytes that
    /// starts here. What `each` does not read of a field is skipped.
    fn message(
        &mut self,
        length: u64,
        mut each: impl FnMut(&mut Self, u64, Field) -> io::Result<()>,
    ) -> io::Result<()> {
        let end = self.at + length;
        while let Some((number, field)) = self.field(end)? {
            let after = match field {
                Field::Bytes(length) => self.at + length,
                _ => self.at,
            };
            each(self, number, field)?;
            let left = after.checked_sub(self.at).ok_or_else(not_onnx)?;
            self.skip(left)?;
        }
        Ok(())
    }

    fn text(&mut self, length: u64) -> io::Result<String> {
        if length > LONGEST_NAME {
            return Err(not_onnx());
        }
        let mut text = vec![0; length as usize];
        self.input.read_exact(&mut text)?;
        self.at += length;
        String::from_utf8(text).map_err(|_| not_onnx())
    }

    /// A `ValueInfoProto`: its name (1) and type (2), of which a tensor's (1)
    /// has an element type (1) and a shape (2) of sides (1), each a length (1)
    /// or a name (2).
    fn value(&mut self, length: u64) -> io::Result<Value> {
        let mut value = Value::default();
        self.message(length, |reader, number, field| {
            match (number, field) {
                (1, Field::Bytes(length)) => value.name = reader.text(length)?,
                (2, Field::Bytes(length)) => reader.message(length, |reader, number, field| {
                    let (1, Field::Bytes(length)) = (number, field) else {
                        return Ok(());
                    };
                    reader.message(length, |reader, number, field| {
                        match (number, field) {
                            (1, Field::Number(element)) => value.element = Some(element),
                            (2, Field::Bytes(length)) => {
                                value.shape = Some(reader.shape(length)?);
                            }
                            _ => {}
                        }
                        Ok(())
                    })
                })?,
                _ => {}
            }
            Ok(())
        })?;
        Ok(value)
    }

    fn shape(&mut self, length: u64) -> io::Result<Vec<Option<u64>>> {
        let mut shape = Vec::new();
        self.message(length, |reader, number, field| {
            let (1, Field::Bytes(length)) = (number, field) else {
                return Ok(());
            };
            if shape.len() == MOST_SIDES {
                return Err(not_onnx());
            }
            let mut side = None;
            reader.message(length, |_, number, field| {
                if let (1, Field::Number(length)) = (number, field) {
                    // -1 is used for any length too.
                    side = i64::try_from(length).ok().and_then(|l| l.try_into().ok());
                }
                Ok(())
            })?;
            shape.push(side);
            Ok(())
        })?;
        Ok(shape)
    }

    /// A `GraphProto`: its weights (5), each with a name (8), what it takes
    /// (11) and what it gives (12).
    fn graph(&mut self, length: u64, signature: &mut Signature) -> io::Result<()> {
        let mut weights = HashSet::new();
        self.message(length, |reader, number, field| {
            let Field::Bytes(length) = field else {
                return Ok(());
            };
            match number {
                5 => reader.message(length, |reader, number, field| {
                    if let (8, Field::Bytes(length)) = (number, field) {
                        weights.insert(reader.text(length)?);
                    }
                    Ok(())
                })?,
                11 => signature.inputs.push(reader.value(length)?),
                12 => signature.outputs.push(reader.value(length)?),
                _ => {}
            }
            Ok(())
        })?;
        // Files of older versions of ONNX list the weights as inputs too.
        signature
            .inputs
            .retain(|input| !weights.contains(&input.name));
        Ok(())
    }
}

/// What the model in the file at `path` takes and gives. An error of the kind
/// [`io::ErrorKind::InvalidData`] or [`io::ErrorKind::UnexpectedEof`] means
/// that it is not an ONNX file.
pub fn signature(path: &Path) -> io::Result<Signature> {
    let file = File::open(path)?;
    let length = file.metadata()?.len();
    let mut reader = Reader {
        input: BufReader::new(file),
        at: 0,
    };
    let mut signature = Signature::default();
    // A `ModelProto`: the version of the format (1) and the graph (7).
    let (mut version, mut graph) = (false, false);
    reader.message(length, |reader, number, field| {
        match (number, field) {
            (1, Field::Number(_)) => version = true,
            (7, Field::Bytes(length)) => {
                graph = true;
                reader.graph(length, &mut signature)?;
            }
            _ => {}
        }
        Ok(())
    })?;
    // Seeking past the end is not an error by itself.
    let whole = reader.input.stream_position()? <= length;
    if !(version && graph && whole) || signature.outputs.is_empty() {
        return Err(not_onnx());
    }
    Ok(signature)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::TempDir;

    fn read(data: &[u8]) -> io::Result<Signature> {
        let dir = TempDir::new(&format!("onnx-{}", blake3::hash(data).to_hex()));
        let path = dir.path().join("model.onnx");
        std::fs::write(&path, data).unwrap();
        signature(&path)
    }

    fn value(name: &str, element: u64, shape: &[Option<u64>]) -> Value {
        Value {
            name: name.to_owned(),
            element: Some(element),
            shape: Some(shape.to_vec()),
        }
    }

    #[test]
    fn reads_what_a_model_takes_and_gives() {
        let tiny = read(include_bytes!("../autotag/testdata/tiny.onnx")).unwrap();
        assert_eq!(
            tiny.inputs,
            [value("input", FLOAT, &[Some(1), Some(3), Some(4), Some(4)])]
        );
        assert_eq!(tiny.outputs, [value("output", FLOAT, &[Some(1), Some(5)])]);
        let rows = read(include_bytes!("../autotag/testdata/tiny-rows.onnx")).unwrap();
        assert_eq!(
            rows.inputs,
            [value("input", FLOAT, &[Some(1), Some(4), Some(4), Some(3)])]
        );
    }

    #[test]
    fn what_is_not_an_onnx_file_is_refused() {
        let tiny = include_bytes!("../autotag/testdata/tiny.onnx");
        for data in [
            &b""[..],
            b"not a model",
            b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR",
            b"PK\x03\x04\0\0\0\0",
            &tiny[..tiny.len() / 2],
            // A version and nothing else.
            b"\x08\x08",
            // A graph longer than the file.
            b"\x08\x08\x3a\xff\xff\xff\xff\x0f",
        ] {
            assert!(read(data).is_err(), "{data:?}");
        }
        for length in 0..tiny.len() {
            // Wherever it is cut off, it does not panic.
            let _ = read(&tiny[..length]);
        }
    }
}
