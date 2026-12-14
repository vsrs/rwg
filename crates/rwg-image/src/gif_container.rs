//! GIF container metadata only. Compressed pixel data goes to the OS codec.

use super::{DecodeError, MAX_BYTES, MAX_FRAMES, error};

pub(super) struct Frame<'a> {
    pub left: usize,
    pub top: usize,
    pub width: usize,
    pub height: usize,
    pub delay_ms: u64,
    pub disposal: u8,
    control: &'a [u8],
    image: &'a [u8],
}

pub(super) struct Container<'a> {
    pub width: usize,
    pub height: usize,
    pub plays: Option<u32>,
    pub frames: Vec<Frame<'a>>,
    header: &'a [u8],
}

struct Reader<'a> {
    bytes: &'a [u8],
    position: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, count: usize) -> Result<&'a [u8], DecodeError> {
        let end = self
            .position
            .checked_add(count)
            .ok_or_else(|| error("GIF size overflow"))?;
        let value = self
            .bytes
            .get(self.position..end)
            .ok_or_else(|| error("Truncated GIF"))?;
        self.position = end;
        Ok(value)
    }

    fn byte(&mut self) -> Result<u8, DecodeError> {
        Ok(self.take(1)?[0])
    }

    fn blocks(&mut self) -> Result<&'a [u8], DecodeError> {
        let start = self.position;
        loop {
            let length = self.byte()? as usize;
            if length == 0 {
                return Ok(&self.bytes[start..self.position]);
            }
            self.take(length)?;
        }
    }

    fn palette(&mut self, packed: u8) -> Result<(), DecodeError> {
        if packed & 0x80 != 0 {
            self.take(3 << ((packed & 7) + 1))?;
        }
        Ok(())
    }
}

fn word(bytes: &[u8]) -> usize {
    usize::from(u16::from_le_bytes([bytes[0], bytes[1]]))
}

impl<'a> Container<'a> {
    pub fn parse(bytes: &'a [u8]) -> Result<Self, DecodeError> {
        let mut reader = Reader { bytes, position: 0 };
        let header = reader.take(13)?;
        if &header[..6] != b"GIF87a" && &header[..6] != b"GIF89a" {
            return Err(error("Invalid GIF signature"));
        }
        let (width, height) = (word(&header[6..]), word(&header[8..]));
        let size = width
            .checked_mul(height)
            .and_then(|n| n.checked_mul(4))
            .filter(|&n| width != 0 && height != 0 && n <= MAX_BYTES / 4)
            .ok_or_else(|| error("GIF canvas exceeds decoded memory limit"))?;
        reader.palette(header[10])?;
        let header = &bytes[..reader.position];
        let mut frames = Vec::new();
        let mut plays = Some(1);
        let mut control = &[][..];
        let mut delay_ms = 100;
        let mut disposal = 0;
        loop {
            let start = reader.position;
            match reader.byte()? {
                0x21 => match reader.byte()? {
                    0xf9 => {
                        if reader.byte()? != 4 {
                            return Err(error("Invalid GIF graphic control size"));
                        }
                        let fields = reader.take(4)?;
                        if reader.byte()? != 0 {
                            return Err(error("Invalid GIF graphic control terminator"));
                        }
                        disposal = (fields[0] >> 2) & 7;
                        if disposal > 3 {
                            return Err(error("Reserved GIF disposal method"));
                        }
                        let delay = word(&fields[1..]);
                        delay_ms = if delay == 0 { 100 } else { delay as u64 * 10 };
                        control = &bytes[start..reader.position];
                    }
                    0xff => {
                        let length = reader.byte()? as usize;
                        let id = reader.take(length)?;
                        let blocks = reader.blocks()?;
                        if (id == b"NETSCAPE2.0" || id == b"ANIMEXTS1.0")
                            && blocks.len() >= 5
                            && blocks[0] >= 3
                            && blocks[1] == 1
                        {
                            let repeats = word(&blocks[2..]);
                            plays = (repeats != 0).then_some(repeats as u32 + 1);
                        }
                    }
                    label => {
                        reader.blocks()?;
                        if label == 0x01 {
                            // Plain text is a graphic block and consumes its control.
                            control = &[];
                            delay_ms = 100;
                            disposal = 0;
                        }
                    }
                },
                0x2c => {
                    let fields = reader.take(9)?;
                    let (left, top) = (word(fields), word(&fields[2..]));
                    let (w, h) = (word(&fields[4..]), word(&fields[6..]));
                    if w == 0 || h == 0 || left + w > width || top + h > height {
                        return Err(error("GIF frame exceeds its canvas"));
                    }
                    if frames.len() >= MAX_FRAMES || size > MAX_BYTES / (frames.len() + 4) {
                        return Err(error("GIF animation exceeds decoded memory/frame limit"));
                    }
                    reader.palette(fields[8])?;
                    reader.byte()?; // LZW minimum code size; the codec validates it.
                    reader.blocks()?;
                    frames.push(Frame {
                        left,
                        top,
                        width: w,
                        height: h,
                        delay_ms,
                        disposal,
                        control,
                        image: &bytes[start..reader.position],
                    });
                    control = &[];
                    delay_ms = 100;
                    disposal = 0;
                }
                0x3b if !frames.is_empty() => break,
                0x3b => return Err(error("GIF has no frames")),
                _ => return Err(error("Invalid GIF block")),
            }
        }
        Ok(Self {
            width,
            height,
            plays,
            frames,
            header,
        })
    }

    /// Isolate one compressed frame for the existing static decoder. Neither
    /// LZW data nor palette indices are changed; only canvas and offsets are.
    /// This avoids differences in native multi-frame compositing semantics.
    pub fn packet(&self, frame: &Frame<'_>, packet: &mut Vec<u8>) {
        packet.clear();
        packet.extend_from_slice(self.header);
        packet[6..8].copy_from_slice(&(frame.width as u16).to_le_bytes());
        packet[8..10].copy_from_slice(&(frame.height as u16).to_le_bytes());
        packet.extend_from_slice(frame.control);
        let start = packet.len();
        packet.extend_from_slice(frame.image);
        packet[start + 1..start + 5].fill(0);
        packet.push(0x3b);
    }
}
