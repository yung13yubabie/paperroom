//! Re-encode clipboard pixels, without carrying arbitrary clipboard metadata into SQLite.
use crate::store::Result;
use image::{ExtendedColorType, ImageEncoder, RgbaImage};
use std::io::{self, Write};

struct CappedPng {
    bytes: Vec<u8>,
    limit: usize,
    exceeded: bool,
}

impl Write for CappedPng {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        if data.len() > self.limit.saturating_sub(self.bytes.len()) {
            self.exceeded = true;
            return Err(io::Error::other("encoded clipboard PNG exceeded limit"));
        }
        // Avoid Vec's geometric growth allocating beyond the attachment cap.
        if self.bytes.capacity() - self.bytes.len() < data.len() {
            let capacity = self.bytes.capacity().saturating_mul(2)
                .max(self.bytes.len() + data.len()).min(self.limit);
            self.bytes.try_reserve_exact(capacity - self.bytes.len()).map_err(io::Error::other)?;
        }
        self.bytes.extend_from_slice(data);
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

pub(crate) fn encode_png(pixels: &RgbaImage, limit: usize) -> Result<Vec<u8>> {
    let (width, height) = pixels.dimensions();
    if !(1..=4096).contains(&width) || !(1..=4096).contains(&height) ||
        u64::from(width) * u64::from(height) > 12 * 1024 * 1024
    {
        return Err("剪貼簿圖片尺寸超過可處理的上限。".into());
    }
    let mut output = CappedPng { bytes: Vec::new(), limit, exceeded: false };
    let result = image::codecs::png::PngEncoder::new(&mut output).write_image(
        pixels.as_raw(), width, height, ExtendedColorType::Rgba8,
    );
    if output.exceeded {
        return Err("剪貼簿圖片存成 PNG 後超過 8 MiB；可先縮小圖片再貼上。".into());
    }
    result?;
    Ok(output.bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn png_uses_a_hard_encoded_limit_and_preserves_alpha() -> Result<()> {
        let input = RgbaImage::from_pixel(8, 7, image::Rgba([2, 3, 4, 90]));
        let actual = encode_png(&input, 8192)?;
        assert!(encode_png(&input, actual.len() - 1).is_err());
        assert_eq!(encode_png(&input, actual.len())?, actual);
        assert_eq!(crate::store::board_images::decode_image(&actual)?, input);
        Ok(())
    }
}
