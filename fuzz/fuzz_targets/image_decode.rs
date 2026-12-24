#![no_main]

use aegis_renderer::{Animation, LoadedImage, load_image};
use libfuzzer_sys::fuzz_target;

const MAX_PIXELS: u64 = 1 << 20;

fuzz_target!(|data: &[u8]| match load_image(data, MAX_PIXELS) {
    Ok(LoadedImage::Bitmap(image)) => {
        assert!(image.width() > 0 && image.height() > 0);
        assert!(u64::from(image.width()) * u64::from(image.height()) <= MAX_PIXELS);
        for frame in Animation::new(data.to_vec()).into_iter().flatten().take(4) {
            let frame = frame.into_bitmap().expect("a bitmap");
            assert_eq!(
                (frame.width(), frame.height()),
                (image.width(), image.height())
            );
        }
    }
    Ok(LoadedImage::Svg(image)) => {
        let _ = image.rasterize(64, 64);
    }
    Err(_) => {}
});
