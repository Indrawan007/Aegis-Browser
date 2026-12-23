#![no_main]

use aegis_renderer::{LoadedImage, load_image};
use libfuzzer_sys::fuzz_target;

const MAX_PIXELS: u64 = 1 << 20;

fuzz_target!(|data: &[u8]| match load_image(data, MAX_PIXELS) {
    Ok(LoadedImage::Bitmap(image)) => {
        assert!(image.width() > 0 && image.height() > 0);
        assert!(u64::from(image.width()) * u64::from(image.height()) <= MAX_PIXELS);
    }
    Ok(LoadedImage::Svg(image)) => {
        let _ = image.rasterize(64, 64);
    }
    Err(_) => {}
});
