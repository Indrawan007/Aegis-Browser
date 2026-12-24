//! Decoding of compressed response bodies (`Content-Encoding`).

use std::io::Read;

use flate2::bufread::{DeflateDecoder, GzDecoder, ZlibDecoder};

use crate::NetworkError;

/// What to ask servers for: what [`decode_body`] can read.
pub(crate) const ACCEPT_ENCODING: &str = "gzip, deflate";

/// Servers have no reason to compress a body again and again.
const MAX_ENCODINGS: usize = 4;

/// Undo the encodings listed in a `Content-Encoding` header.
///
/// `max` bounds the output of each step, so that a small body cannot grow into
/// one that fills the memory.
pub(crate) fn decode_body(
    mut body: Vec<u8>,
    encodings: &str,
    max: usize,
) -> Result<Vec<u8>, NetworkError> {
    let encodings: Vec<String> = encodings
        .split(',')
        .map(|encoding| encoding.trim().to_ascii_lowercase())
        .filter(|encoding| !encoding.is_empty() && encoding != "identity")
        .collect();
    if encodings.len() > MAX_ENCODINGS {
        return Err(NetworkError::Encoding(format!(
            "more than {MAX_ENCODINGS} encodings"
        )));
    }
    // The header lists them in the order in which the server applied them.
    for encoding in encodings.iter().rev() {
        // Such as the answer to a HEAD request.
        if body.is_empty() {
            break;
        }
        body = match encoding.as_str() {
            "gzip" | "x-gzip" => gunzip(&body, max)?,
            "deflate" => inflate(&body, max)?,
            "br" | "zstd" | "dcb" | "dcz" | "compress" | "x-compress" => {
                return Err(NetworkError::Encoding(format!(
                    "`{encoding}` is not supported"
                )));
            }
            // Some servers send names that mean nothing, such as `utf-8`.
            // Like other browsers, take the body as it is.
            _ => body,
        };
    }
    Ok(body)
}

/// Like other browsers, ignore bytes after the compressed data.
fn gunzip(mut input: &[u8], max: usize) -> Result<Vec<u8>, NetworkError> {
    let mut output = Vec::new();
    loop {
        read_limited(GzDecoder::new(&mut input), &mut output, max)?;
        // The format allows several files in a row, which form one body.
        if !input.starts_with(&[0x1f, 0x8b, 8]) {
            return Ok(output);
        }
    }
}

/// `deflate` means the zlib format, but some servers leave out its header.
fn inflate(input: &[u8], max: usize) -> Result<Vec<u8>, NetworkError> {
    let mut output = Vec::new();
    let has_header = matches!(input, [first, second, ..]
        if first & 0x0f == 8 && u16::from_be_bytes([*first, *second]) % 31 == 0);
    if has_header {
        read_limited(ZlibDecoder::new(input), &mut output, max)?;
    } else {
        read_limited(DeflateDecoder::new(input), &mut output, max)?;
    }
    Ok(output)
}

/// Append everything from `reader`; `output` may not get longer than `max`.
fn read_limited(reader: impl Read, output: &mut Vec<u8>, max: usize) -> Result<(), NetworkError> {
    let left = max.saturating_sub(output.len()) as u64;
    reader
        .take(left.saturating_add(1))
        .read_to_end(output)
        .map_err(|error| NetworkError::Encoding(error.to_string()))?;
    if output.len() > max {
        return Err(NetworkError::BodyTooLarge { max });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::Compression;
    use flate2::read::{DeflateEncoder, GzEncoder, ZlibEncoder};

    const TEXT: &[u8] = b"Halo, halo, halo dunia";

    fn all(mut reader: impl Read) -> Vec<u8> {
        let mut output = Vec::new();
        reader.read_to_end(&mut output).unwrap();
        output
    }

    fn gzip(data: &[u8]) -> Vec<u8> {
        all(GzEncoder::new(data, Compression::default()))
    }

    fn decode(body: &[u8], encodings: &str) -> Result<Vec<u8>, NetworkError> {
        decode_body(body.to_vec(), encodings, 1000)
    }

    #[test]
    fn undoes_encodings() {
        let zlib = all(ZlibEncoder::new(TEXT, Compression::default()));
        let raw = all(DeflateEncoder::new(TEXT, Compression::default()));
        let gzip_of_zlib = gzip(&zlib);
        for (body, encodings) in [
            (TEXT, ""),
            (TEXT, "identity"),
            (TEXT, "utf-8"),
            (&gzip(TEXT)[..], "gzip"),
            (&gzip(TEXT)[..], " X-GZIP , identity"),
            (&zlib[..], "deflate"),
            (&raw[..], "deflate"),
            (&gzip_of_zlib[..], "deflate, gzip"),
        ] {
            assert_eq!(decode(body, encodings).unwrap(), TEXT, "{encodings}");
        }
        assert_eq!(decode(b"", "gzip").unwrap(), b"");
    }

    #[test]
    fn joins_gzip_members_and_ignores_what_follows() {
        let mut body = gzip(b"satu ");
        body.extend(gzip(b"dua"));
        body.extend(b"\0\0\0");
        assert_eq!(decode(&body, "gzip").unwrap(), b"satu dua");
    }

    #[test]
    fn rejects_broken_and_unsupported_bodies() {
        let mut wrong_checksum = gzip(TEXT);
        let checksum = wrong_checksum.len() - 8;
        wrong_checksum[checksum] ^= 1;
        let truncated = gzip(TEXT);
        let truncated = &truncated[..truncated.len() / 2];
        for (body, encodings) in [
            (&wrong_checksum[..], "gzip"),
            (truncated, "gzip"),
            (TEXT, "gzip"),
            (TEXT, "br"),
            (TEXT, "gzip, gzip, gzip, gzip, gzip"),
        ] {
            let result = decode(body, encodings);
            assert!(
                matches!(result, Err(NetworkError::Encoding(_))),
                "{encodings}: {result:?}"
            );
        }
    }

    #[test]
    fn limits_the_decoded_size() {
        assert_eq!(decode(&gzip(&[0; 1000]), "gzip").unwrap().len(), 1000);
        let too_large = Err(NetworkError::BodyTooLarge { max: 1000 });
        assert_eq!(decode(&gzip(&[0; 1001]), "gzip"), too_large);
        let bomb = gzip(&[0; 5_000_000]);
        assert!(bomb.len() < 10_000);
        assert_eq!(decode(&bomb, "gzip"), too_large);
        // Several members share the limit.
        let mut members = gzip(&[0; 600]);
        members.extend(gzip(&[0; 600]));
        assert_eq!(decode(&members, "gzip"), too_large);
    }
}
