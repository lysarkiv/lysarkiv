//! The XMP packets in `Adobe_AdditionalMetadata.xmp`: a 4-byte big-endian
//! uncompressed length, then a zlib stream (older catalogs may hold the
//! packet as plain text).

/// The largest packet inflated; the XMP reader refuses larger ones anyway.
const MAX_PACKET: usize = 4 << 20;

/// The packet in a stored blob, or `None` when it is malformed or too large.
pub fn packet(blob: &[u8]) -> Option<Vec<u8>> {
    if blob.starts_with(b"<") || blob.starts_with(b"\xef\xbb\xbf") {
        return (blob.len() <= MAX_PACKET).then(|| blob.to_vec());
    }
    let (length, stream) = blob.split_first_chunk::<4>()?;
    let length = usize::try_from(u32::from_be_bytes(*length)).ok()?;
    if length > MAX_PACKET {
        return None;
    }
    let packet = miniz_oxide::inflate::decompress_to_vec_zlib_with_limit(stream, length).ok()?;
    (packet.len() == length).then_some(packet)
}

/// The packet's `dc:title`, if any.
pub fn title(blob: &[u8]) -> Option<String> {
    title_of_packet(&packet(blob)?)
}

/// `dc:title` of an uncompressed packet. Only packets that mention a
/// `title` property are parsed, so most images cost just the inflate.
pub fn title_of_packet(packet: &[u8]) -> Option<String> {
    if !packet.windows(6).any(|window| window == b":title") {
        return None;
    }
    raw_loader::read_xmp_packet(packet)?
        .title
        .map(|title| title.trim().to_owned())
        .filter(|title| !title.is_empty())
}

/// Compresses `packet` the way the catalog stores it (for fixtures).
pub fn blob(packet: &[u8]) -> Vec<u8> {
    let length = u32::try_from(packet.len()).unwrap_or(u32::MAX);
    let mut blob = length.to_be_bytes().to_vec();
    blob.extend(miniz_oxide::deflate::compress_to_vec_zlib(packet, 6));
    blob
}
