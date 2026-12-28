//! Made-up ONNX files for the tests: only what says what a model takes and
//! gives, which is all that is read before a model is run.

/// A field of a message that holds bytes.
fn bytes(number: u8, data: &[u8]) -> Vec<u8> {
    let mut field = vec![number << 3 | 2];
    field.extend(varint(data.len() as u64));
    field.extend_from_slice(data);
    field
}

fn varint(mut number: u64) -> Vec<u8> {
    let mut written = Vec::new();
    while number >= 0x80 {
        written.push(number as u8 | 0x80);
        number >>= 7;
    }
    written.push(number as u8);
    written
}

/// A tensor of 32-bit floats. A side of 0 is one of any length.
fn value(name: &str, shape: &[u64]) -> Vec<u8> {
    let sides: Vec<u8> = shape
        .iter()
        .flat_map(|&side| {
            let length = if side == 0 {
                bytes(2, b"any")
            } else {
                [vec![1 << 3], varint(side)].concat()
            };
            bytes(1, &length)
        })
        .collect();
    let tensor = [vec![1 << 3, 1], bytes(2, &sides)].concat();
    [bytes(1, name.as_bytes()), bytes(2, &bytes(1, &tensor))].concat()
}

/// A model that takes and gives these.
pub fn onnx(inputs: &[(&str, &[u64])], outputs: &[(&str, &[u64])]) -> Vec<u8> {
    let mut graph = Vec::new();
    // A weight, listed as an input too, as older files do.
    graph.extend(bytes(5, &bytes(8, b"weight")));
    graph.extend(bytes(11, &value("weight", &[3])));
    for (name, shape) in inputs {
        graph.extend(bytes(11, &value(name, shape)));
    }
    for (name, shape) in outputs {
        graph.extend(bytes(12, &value(name, shape)));
    }
    [vec![1 << 3, 8], bytes(7, &graph)].concat()
}
