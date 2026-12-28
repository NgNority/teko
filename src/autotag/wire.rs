//! What the app and the tagger's process say to each other, over the process's
//! standard input and output.

use std::io::{self, Read, Write};

use super::Prepared;

/// Starts every reply. Libraries may print to standard output too, and what
/// comes before this is passed over.
const MAGIC: [u8; 8] = *b"\0\x01tagger";
/// No message is longer than this, so a garbled length is not taken at its word.
const LONGEST: usize = 256 << 20;

/// What the process says: first whether it is ready, then one reply for each
/// picture.
#[derive(Debug, PartialEq)]
pub enum Reply {
    Ready,
    /// The tagger's folder cannot be used, on any device.
    Broken(String),
    /// The model could not be loaded on the device asked for.
    NoDevice(String),
    /// This picture could not be run.
    Failed(String),
    /// One score for each tag.
    Scores(Vec<f32>),
}

fn number(input: &mut impl Read) -> io::Result<u32> {
    let mut bytes = [0; 4];
    input.read_exact(&mut bytes)?;
    Ok(u32::from_le_bytes(bytes))
}

fn body(input: &mut impl Read, length: usize) -> io::Result<Vec<u8>> {
    if length > LONGEST {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "a message is too long",
        ));
    }
    let mut body = vec![0; length];
    input.read_exact(&mut body)?;
    Ok(body)
}

pub fn write_reply(output: &mut impl Write, reply: &Reply) -> io::Result<()> {
    let scores;
    let (kind, body): (u8, &[u8]) = match reply {
        Reply::Ready => (0, &[]),
        Reply::Broken(why) => (1, why.as_bytes()),
        Reply::NoDevice(why) => (2, why.as_bytes()),
        Reply::Failed(why) => (3, why.as_bytes()),
        Reply::Scores(all) => {
            scores = all
                .iter()
                .flat_map(|score| score.to_le_bytes())
                .collect::<Vec<u8>>();
            (4, &scores)
        }
    };
    output.write_all(&MAGIC)?;
    output.write_all(&[kind])?;
    output.write_all(&(body.len() as u32).to_le_bytes())?;
    output.write_all(body)?;
    output.flush()
}

/// The next reply, past anything else that was printed.
pub fn read_reply(input: &mut impl Read) -> io::Result<Reply> {
    let mut last = [0xff; MAGIC.len()];
    while last != MAGIC {
        let mut byte = [0];
        input.read_exact(&mut byte)?;
        last.rotate_left(1);
        last[MAGIC.len() - 1] = byte[0];
    }
    let mut kind = [0];
    input.read_exact(&mut kind)?;
    let length = number(input)? as usize;
    let body = body(input, length)?;
    let text = || String::from_utf8_lossy(&body).into_owned();
    Ok(match kind[0] {
        0 => Reply::Ready,
        1 => Reply::Broken(text()),
        2 => Reply::NoDevice(text()),
        3 => Reply::Failed(text()),
        4 => Reply::Scores(
            body.as_chunks::<4>()
                .0
                .iter()
                .map(|bytes| f32::from_le_bytes(*bytes))
                .collect(),
        ),
        _ => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "a reply of an unknown kind",
            ));
        }
    })
}

pub fn write_picture(output: &mut impl Write, picture: &Prepared) -> io::Result<()> {
    output.write_all(&picture.side.to_le_bytes())?;
    output.write_all(&(picture.pixels.len() as u32).to_le_bytes())?;
    output.write_all(&picture.pixels)?;
    output.flush()
}

pub fn read_picture(input: &mut impl Read) -> io::Result<Prepared> {
    let side = number(input)?;
    let length = number(input)? as usize;
    let pixels = body(input, length)?;
    Ok(Prepared { side, pixels })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_written_is_read_back_past_other_printing() {
        let replies = [
            Reply::Ready,
            Reply::Broken("broken".into()),
            Reply::NoDevice("no device".into()),
            Reply::Failed("failed".into()),
            Reply::Scores(vec![0.0, 0.5, 1.0]),
        ];
        let mut written = b"a library says hello\n\0\x01tag".to_vec();
        for reply in &replies {
            write_reply(&mut written, reply).unwrap();
            written.extend(b"and goes on\n");
        }
        let mut input = written.as_slice();
        for reply in &replies {
            assert_eq!(&read_reply(&mut input).unwrap(), reply);
        }
        assert!(read_reply(&mut input).is_err());

        let picture = Prepared {
            side: 1,
            pixels: vec![1, 2, 3, 4, 5, 6],
        };
        let mut written = Vec::new();
        write_picture(&mut written, &picture).unwrap();
        let read = read_picture(&mut written.as_slice()).unwrap();
        assert_eq!((read.side, read.pixels), (1, picture.pixels));
        assert!(read_picture(&mut &written[..5]).is_err());
    }
}
