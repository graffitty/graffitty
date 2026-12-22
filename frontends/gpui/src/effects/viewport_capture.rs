// Comparison-only source binding and readback on the live filter command buffer.
use metal::{CommandBufferRef, DeviceRef, Texture, TextureRef};
use std::{
    cell::OnceCell,
    path::PathBuf,
    sync::atomic::{AtomicBool, Ordering},
};

type SavedInk = (Option<Texture>, [f32; 8]);

pub(super) fn saved_texture(device: &DeviceRef) -> Option<SavedInk> {
    thread_local! { static SAVED: OnceCell<Option<SavedInk>> = const { OnceCell::new() }; }
    SAVED.with(|slot| {
        slot.get_or_init(|| {
            let settings = std::env::var("GRAFFITTY_TEST_SAVED_INK_PARAMS").ok()?;
            let (size, params): ([u64; 2], [f32; 8]) = serde_json::from_str(&settings).unwrap();
            let Some(path) = std::env::var_os("GRAFFITTY_TEST_SAVED_INK") else {
                return Some((None, params));
            };
            let bytes = std::fs::read(path).unwrap();
            assert_eq!(bytes.len() as u64, size[0] * size[1] * 8);
            let desc = metal::TextureDescriptor::new();
            desc.set_width(size[0]);
            desc.set_height(size[1]);
            desc.set_pixel_format(metal::MTLPixelFormat::RGBA16Float);
            desc.set_usage(metal::MTLTextureUsage::ShaderRead);
            desc.set_storage_mode(metal::MTLStorageMode::Shared);
            let texture = device.new_texture(&desc);
            texture.replace_region(
                metal::MTLRegion::new_2d(0, 0, size[0], size[1]),
                0,
                bytes.as_ptr().cast(),
                size[0] * 8,
            );
            Some((Some(texture), params))
        })
        .clone()
    })
}

fn evidence() -> PathBuf {
    std::env::var_os("GRAFFITTY_TEST_EVIDENCE").unwrap().into()
}

pub(super) fn arm() -> bool {
    static TAKEN: AtomicBool = AtomicBool::new(false);
    !TAKEN.load(Ordering::Relaxed)
        && evidence().join("gpui-4300.png").exists()
        && !TAKEN.swap(true, Ordering::Relaxed)
}

pub(super) fn record_geometry(size: [u64; 2], source: [u64; 2], uniforms: &[f32; 12]) {
    std::fs::write(
        evidence().join("metal-geometry.json"),
        serde_json::to_vec(&(size, source, uniforms)).unwrap(),
    )
    .unwrap();
}

pub(super) fn readback(texture: &TextureRef, commands: &CommandBufferRef, name: &str, bpp: u64) {
    let row = texture.width() * bpp;
    let stride = row.next_multiple_of(256);
    let length = stride * texture.height();
    let buffer = texture
        .device()
        .new_buffer(length, metal::MTLResourceOptions::StorageModeShared);
    let encoder = commands.new_blit_command_encoder();
    encoder.copy_from_texture_to_buffer(
        texture,
        0,
        0,
        metal::MTLOrigin { x: 0, y: 0, z: 0 },
        metal::MTLSize::new(texture.width(), texture.height(), 1),
        &buffer,
        0,
        stride,
        length,
        metal::MTLBlitOption::empty(),
    );
    encoder.end_encoding();
    let path = evidence().join(name);
    let done = block::ConcreteBlock::new(move |cmd: &CommandBufferRef| {
        if cmd.status() != metal::MTLCommandBufferStatus::Completed {
            return;
        }
        let bytes =
            unsafe { std::slice::from_raw_parts(buffer.contents().cast::<u8>(), length as usize) };
        let mut packed = Vec::with_capacity(bytes.len());
        for line in bytes.chunks_exact(stride as usize) {
            packed.extend_from_slice(&line[..row as usize]);
        }
        std::fs::write(&path, packed).unwrap();
    })
    .copy();
    commands.add_completed_handler(&done);
}
