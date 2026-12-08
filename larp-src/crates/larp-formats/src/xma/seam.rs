//! XMA input buffer continuation, adapted from DropItLikeItsHot 1.2.4.
use super::{packet, Frame, HEADER_BITS, PACKET_BITS, LENGTH_BITS};
/// Bit positions in a buffer of packets, skipping each packet's header and
/// the packets of other streams.
struct Cursor<'a> {
    data: &'a [u8],
    pos: usize,
    /// The packet where a second input buffer begins in `data`
    /// ([`read_frame_across`]; [`NO_SEAM`] for one buffer): the stream goes
    /// on there only if the first buffer's packets lead to it exactly.
    seam: usize,
}

/// [`Cursor::seam`] of one buffer.
const NO_SEAM: usize = usize::MAX;

/// The packet the stream goes on in after packet `previous - 1`, which
/// says `skip` packets of other streams follow it; `None` when that jumps
/// over the seam. Where an interleaved stream goes on in the next buffer
/// when its last packet in the first says other streams' packets follow
/// is not documented, so such a frame is not read across ([`Across::Skip`]).
/// A skip that lands on the seam itself goes on there. With one buffer,
/// always `previous + skip`.
fn next_packet(previous: usize, skip: usize, seam: usize) -> Option<usize> {
    let next = previous + skip;
    (previous > seam || next <= seam).then_some(next)
}

impl Cursor<'_> {
    fn bit(&mut self) -> Option<u32> {
        if self.pos.is_multiple_of(PACKET_BITS) {
            // Leaving a packet: jump over the other streams' packets.
            let previous = self.pos / PACKET_BITS;
            if previous > 0 {
                let skip = packet(self.data, previous - 1)?.skip as usize;
                self.pos = next_packet(previous, skip, self.seam)? * PACKET_BITS;
            }
            self.pos += HEADER_BITS;
        }
        let byte = *self.data.get(self.pos / 8)?;
        let bit = (byte >> (7 - self.pos % 8)) & 1;
        self.pos += 1;
        Some(bit as u32)
    }

    fn bits(&mut self, n: u32) -> Option<u32> {
        (0..n).try_fold(0, |v, _| Some(v << 1 | self.bit()?))
    }


}

/// [`read_frame`] in `data` with a second buffer from packet `seam` on;
/// also the bit after the frame's last.
fn read_frame_in(data: &[u8], start: usize, seam: usize) -> Option<(Frame, usize)> {
    let mut cursor = Cursor { data, pos: start, seam };
    let bits = cursor.bits(LENGTH_BITS)? as usize;
    if bits <= LENGTH_BITS as usize || bits == 0x7fff {
        return None;
    }
    let mut out = Vec::with_capacity(bits.div_ceil(8));
    let mut cursor = Cursor { data, pos: start, seam };
    let mut rem_bytes = bits / 8;
    while rem_bytes > 0 {
        let in_packet = cursor.pos % PACKET_BITS;
        if in_packet == 0 {
            let previous = cursor.pos / PACKET_BITS;
            if previous > 0 {
                let skip = packet(data, previous - 1)?.skip as usize;
                cursor.pos = next_packet(previous, skip, seam)? * PACKET_BITS;
            }
            cursor.pos += HEADER_BITS;
        }
        let in_packet = cursor.pos % PACKET_BITS;
        let avail_bytes = (PACKET_BITS - in_packet) / 8;
        if avail_bytes == 0 {
            out.push(cursor.bits(8)? as u8);
            rem_bytes -= 1;
            continue;
        }
        let n = rem_bytes.min(avail_bytes);
        let at = cursor.pos / 8;
        let shift = cursor.pos & 7;
        if shift == 0 {
            out.extend_from_slice(data.get(at..at + n)?);
        } else {
            let src = data.get(at..at + n + 1)?;
            let rshift = 8 - shift;
            out.extend(src.windows(2).map(|pair| (pair[0] << shift) | (pair[1] >> rshift)));
        }
        cursor.pos += n * 8;
        rem_bytes -= n;
    }
    let tail = (bits % 8) as u32;
    if tail != 0 {
        out.push((cursor.bits(tail)? << (8 - tail)) as u8);
    }
    let end = cursor.pos;
    let next = next_frame(data, start, end, seam);
    Some((
        Frame {
            data: out,
            bits,
            start,
            next,
        },
        end,
    ))
}

/// Whether the frame at bit `start` of `data` runs past the end of `data`,
/// where [`read_frame`] gives `None` as it does past the last frame: its
/// length field is cut by the end, or the field is a frame's and its bits
/// are not all there. Such a frame goes on in the next input buffer
/// ([`read_frame_across`]). A cut field of ones only is padding.
pub fn crosses_end(data: &[u8], start: usize) -> bool {
    crosses_end_in(data, start, NO_SEAM)
}

/// [`crosses_end`] of `data` with a second buffer from packet `seam` on.
fn crosses_end_in(data: &[u8], start: usize, seam: usize) -> bool {
    if start >= data.len().saturating_mul(8) {
        return false;
    }
    let mut cursor = Cursor { data, pos: start, seam };
    let mut length = 0u32;
    for i in 0..LENGTH_BITS {
        match cursor.bit() {
            Some(bit) => length = length << 1 | bit,
            None => return length != (1 << i) - 1,
        }
    }
    length as usize > LENGTH_BITS as usize && length != 0x7fff && read_frame_in(data, start, seam).is_none()
}

/// Why [`read_frame_across`] did not read a frame across two buffers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Across {
    /// A packet of the first buffer the frame runs through says other
    /// streams' packets follow it past the buffer's end: where the stream
    /// goes on in the next buffer is not known ([`next_packet`]).
    Skip,
    /// The frame runs past the end of the next buffer too.
    Short,
    /// The next buffer does not go on with the frame: its headers say
    /// otherwise (another stream, the same one from elsewhere, memory that
    /// holds no stream), or what is read there is no frame.
    Other,
}

/// The frame that begins at bit `start` of a buffer and runs past its end
/// ([`crosses_end`]), read on into the next buffer: `joined` is the first
/// buffer's packets from the frame's own on (`seam` of them, `start` a bit
/// in them), then the next buffer's. The stream goes on at the next
/// buffer's first packet, after its header, when the first buffer's
/// packets lead there exactly. Positions, `next` too, are in `joined`.
///
/// Only when the next buffer's headers continue the frame: each of its
/// packets the frame runs through whole has no frame start, and the one it
/// ends in either has a frame start exactly where this one ends, or has
/// none and is padding (ones) from there to its end. Another stream, the
/// same one from elsewhere, or a buffer of zeros is not taken for the rest.
/// (Ported from DropItLikeItsHot 4da900355 / 1fa25c727.)
pub fn read_frame_across(joined: &[u8], start: usize, seam: usize) -> Result<Frame, Across> {
    let seam_bits = seam.checked_mul(PACKET_BITS).ok_or(Across::Other)?;
    if start >= seam_bits {
        return Err(Across::Other);
    }
    // The first buffer's packets the frame runs through, as the cursor
    // leaves them.
    let mut p = start / PACKET_BITS;
    while p < seam {
        let skip = packet(joined, p).ok_or(Across::Other)?.skip as usize;
        p = next_packet(p + 1, skip, seam).ok_or(Across::Skip)?;
    }
    let Some((frame, end)) = read_frame_in(joined, start, seam) else {
        return Err(if crosses_end_in(joined, start, seam) {
            Across::Short
        } else {
            Across::Other
        });
    };
    if end <= seam_bits + HEADER_BITS {
        return Err(Across::Other);
    }
    let mut p = seam;
    loop {
        let header = packet(joined, p).ok_or(Across::Other)?;
        let packet_end = (p + 1) * PACKET_BITS;
        if end <= packet_end {
            let continues = if header.frames == 0 {
                ones(joined, end, packet_end)
            } else {
                end == p * PACKET_BITS + HEADER_BITS + header.first_frame_bit as usize
            };
            return if continues { Ok(frame) } else { Err(Across::Other) };
        }
        if header.frames != 0 {
            return Err(Across::Other);
        }
        p = next_packet(p + 1, header.skip as usize, NO_SEAM).ok_or(Across::Other)?;
    }
}

/// Whether bits `from..to` of `data` are all ones (none: true).
fn ones(data: &[u8], from: usize, to: usize) -> bool {
    (from..to).all(|p| data.get(p / 8).is_some_and(|byte| byte >> (7 - p % 8) & 1 == 1))
}

/// Where the frame after the one at `start`..`end` begins: right after it,
/// unless it was the last frame to begin in its packet and the rest of that
/// packet is padding.
fn next_frame(data: &[u8], start: usize, end: usize, seam: usize) -> Option<usize> {
    let index = start / PACKET_BITS;
    let header = packet(data, index)?;
    let mut at = index * PACKET_BITS + HEADER_BITS + header.first_frame_bit as usize;
    let mut number = 0;
    while at < start {
        let mut cursor = Cursor { data, pos: at, seam };
        let bits = cursor.bits(LENGTH_BITS)? as usize;
        // The same rule as `read_frame`: a length that does not cover its own
        // field is not a frame. A zero length would never move `at`, so a
        // damaged packet would loop here for good.
        if bits <= LENGTH_BITS as usize {
            return None;
        }
        at += bits;
        number += 1;
    }
    let last = number + 1 >= header.frames;
    let mut end = end;
    // A frame that ends in a packet where no frame begins (the tail of a frame
    // that crossed packets, then padding) is the last one before the next
    // packet that has frames.
    let ends_in_packet_without_frames =
        end / PACKET_BITS != index && !end.is_multiple_of(PACKET_BITS) && packet(data, end / PACKET_BITS)?.frames == 0;
    if end.is_multiple_of(PACKET_BITS) || (last && end / PACKET_BITS == index) || ends_in_packet_without_frames {
        // The next frame begins in the next packet of this stream that has one;
        // a packet with none (a frame spans all of it) holds no start.
        let mut next = next_packet(
            (end - 1) / PACKET_BITS + 1,
            packet(data, (end - 1) / PACKET_BITS)?.skip as usize,
            seam,
        )?;
        let mut header = packet(data, next)?;
        while header.frames == 0 {
            next = next_packet(next + 1, header.skip as usize, seam)?;
            header = packet(data, next)?;
        }
        end = next * PACKET_BITS + HEADER_BITS + header.first_frame_bit as usize;
    }
    (end / 8 < data.len()).then_some(end)
}

