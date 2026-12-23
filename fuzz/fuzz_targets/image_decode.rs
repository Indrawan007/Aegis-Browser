#![no_main]

use aegis_renderer::decode_image;
use libfuzzer_sys::fuzz_target;

const MAX_PIXELS: u64 = 1 << 20;

fuzz_target!(|data: &[u8]| {
    if let Ok(image) = decode_image(data, MAX_PIXELS) {
        assert!(image.width() > 0 && image.height() > 0);
        assert!(u64::from(image.width()) * u64::from(image.height()) <= MAX_PIXELS);
    }
});
