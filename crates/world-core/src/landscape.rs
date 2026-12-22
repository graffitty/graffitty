//! GFT1 streams one material at a time. A shared linear HDR atlas uses the
//! second UV pair. Diffuse and emission images use the repeating first pair.
use std::io::{self, Read};
use std::sync::Arc;

pub const VERTEX_BYTES: u32 = 28;

/// Keep at most 1/16 of physical memory for replayable landscape materials.
/// Smaller devices stream into a fixed view, leaving room for render targets,
/// the decoder and the terminal workspace.
pub fn mobile_material_budget(physical_bytes: u64) -> u64 {
    const MIB: u64 = 1024 * 1024;
    if physical_bytes < 5 * 1024 * MIB {
        0
    } else {
        (physical_bytes / 16).min(512 * MIB)
    }
}

/// A moving camera can lower the validated scenery scale, never raise it.
pub fn render_scale(still: f32, motion: f32, moving: bool) -> f32 {
    if moving { still.min(motion) } else { still }
}

pub struct Light {
    pub width: u32,
    pub height: u32,
    /// RGBA16Float. RGB contains linear irradiance after gain. Alpha stores shadow fill.
    pub pixels: Vec<u8>,
    pub exposure: f32,
    pub white: f32,
}

pub struct Material {
    pub diffuse: Vec<u8>,
    pub emission: Option<Vec<u8>>,
    pub strength: f32,
    pub vertices: Vec<u8>,
    pub indices: Vec<u8>,
    pub light: Option<Arc<Light>>,
}

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

fn word(r: &mut impl Read) -> io::Result<u32> {
    let mut buf = [0; 4];
    r.read_exact(&mut buf)?;
    Ok(u32::from_le_bytes(buf))
}

fn bytes(r: &mut impl Read, len: u32) -> io::Result<Vec<u8>> {
    let mut data = Vec::new();
    r.take(len.into()).read_to_end(&mut data)?;
    if data.len() != len as usize {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    Ok(data)
}

fn image(r: &mut impl Read) -> io::Result<Option<Vec<u8>>> {
    match word(r)? {
        0 => Ok(None),
        n @ 1..=134_217_728 => bytes(r, n).map(Some),
        _ => Err(invalid("world texture exceeds 128 MiB")),
    }
}

/// Read a complete landscape, stopping immediately when the consumer cancels.
pub fn stream<E: From<io::Error>>(
    mut r: impl Read,
    mut send: impl FnMut(Material) -> Result<(), E>,
) -> Result<(), E> {
    if word(&mut r)? != u32::from_le_bytes(*b"GFT1") {
        return Err(invalid("invalid landscape").into());
    }
    let count = word(&mut r)?;
    if !(1..=4096).contains(&count) {
        return Err(invalid("invalid material count").into());
    }
    let width = word(&mut r)?;
    let height = word(&mut r)?;
    let exposure = f32::from_bits(word(&mut r)?);
    let white = f32::from_bits(word(&mut r)?);
    if ![exposure, white].iter().all(|v| v.is_finite() && *v > 0.) {
        return Err(invalid("invalid light grading").into());
    }
    let light = match (width, height) {
        (0, 0) => None,
        (1..=4096, 1..=4096) => {
            let pixels = bytes(&mut r, width * height * 8)?;
            // Binary16 exponent 31 represents infinity or NaN.
            if pixels.chunks_exact(2).any(|v| v[1] & 0x7c == 0x7c) {
                return Err(invalid("non-finite lightmap").into());
            }
            Some(Arc::new(Light {
                width,
                height,
                exposure,
                white,
                pixels,
            }))
        }
        _ => return Err(invalid("invalid lightmap dimensions").into()),
    };
    for _ in 0..count {
        let diffuse = image(&mut r)?.ok_or_else(|| invalid("missing diffuse texture"))?;
        let emission = image(&mut r)?;
        let strength = f32::from_bits(word(&mut r)?);
        if !strength.is_finite()
            || strength < 0.
            || (emission.is_none() && strength != 0.)
            || (light.is_none() && emission.is_some())
        {
            return Err(invalid("invalid emission").into());
        }
        let nv = word(&mut r)?;
        let ni = word(&mut r)?;
        if !(1..=5_000_000).contains(&nv) || !(3..=24_000_000).contains(&ni) || ni % 3 != 0 {
            return Err(invalid("invalid geometry size").into());
        }
        let vertices = bytes(&mut r, nv * VERTEX_BYTES)?;
        let indices = bytes(&mut r, ni * 4)?;
        if indices
            .chunks_exact(4)
            .any(|v| u32::from_le_bytes(v.try_into().unwrap()) >= nv)
        {
            return Err(invalid("invalid index").into());
        }
        if vertices
            .chunks_exact(4)
            .any(|v| !f32::from_le_bytes(v.try_into().unwrap()).is_finite())
        {
            return Err(invalid("invalid vertex").into());
        }
        send(Material {
            diffuse,
            emission,
            strength,
            vertices,
            indices,
            light: light.clone(),
        })?;
    }
    loop {
        match r.read(&mut [0]) {
            Ok(0) => return Ok(()),
            Ok(_) => return Err(invalid("trailing landscape data").into()),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e.into()),
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn mobile_material_budget_is_bounded_and_unknown_memory_streams() {
        const MIB: u64 = 1024 * 1024;
        assert_eq!(mobile_material_budget(0), 0);
        assert_eq!(mobile_material_budget(4096 * MIB), 0);
        assert_eq!(mobile_material_budget(6144 * MIB), 384 * MIB);
        assert_eq!(mobile_material_budget(12288 * MIB), 512 * MIB);
    }

    #[test]
    fn camera_motion_only_reduces_resolution() {
        assert_eq!(super::render_scale(0.8, 0.5, true), 0.5);
        assert_eq!(super::render_scale(0.8, 0.5, false), 0.8);
        assert_eq!(super::render_scale(0.6, 1., true), 0.6);
    }


    use super::*;

    fn fixture(lit: bool, count: u32) -> Vec<u8> {
        let mut data = b"GFT1".to_vec();
        let n = u32::from(lit);
        for v in [count, n, n, 1.2f32.to_bits(), 6f32.to_bits()] {
            data.extend(v.to_le_bytes());
        }
        if lit {
            data.extend([0, 60, 0, 60, 0, 60, 0, 60]);
        }
        for _ in 0..count {
            data.extend([1, 0, 0, 0, 42]);
            data.extend(n.to_le_bytes());
            if lit {
                data.push(55);
            }
            for v in [(n as f32).to_bits(), 3, 3] {
                data.extend(v.to_le_bytes());
            }
            for _ in 0..3 {
                for v in [0f32, 0., 0., -3., 2., 0.25, 0.75] {
                    data.extend(v.to_le_bytes());
                }
            }
            for i in 0u32..3 {
                data.extend(i.to_le_bytes());
            }
        }
        data
    }

    #[test]
    fn independent_uvs_and_one_atlas_across_materials() {
        let mut atlas = None;
        let mut seen = 0;
        stream::<io::Error>(&fixture(true, 2)[..], |part| {
            assert_eq!(part.emission.unwrap(), [55]);
            assert_eq!(part.strength, 1.);
            assert_eq!(&part.vertices[12..16], &(-3f32).to_le_bytes());
            assert_eq!(&part.vertices[20..24], &0.25f32.to_le_bytes());
            let light = part.light.unwrap();
            assert!(Arc::ptr_eq(
                atlas.get_or_insert_with(|| light.clone()),
                &light
            ));
            seen += 1;
            Ok(())
        })
        .unwrap();
        assert_eq!(seen, 2);
        stream::<io::Error>(&fixture(false, 1)[..], |part| {
            assert!(part.light.is_none() && part.emission.is_none());
            Ok(())
        })
        .unwrap();
    }

    #[test]
    fn interrupted_end_check_still_rejects_trailing_bytes() {
        struct InterruptedOnce(bool);
        impl Read for InterruptedOnce {
            fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
                if std::mem::replace(&mut self.0, true) {
                    Ok(0)
                } else {
                    Err(io::ErrorKind::Interrupted.into())
                }
            }
        }
        let data = fixture(true, 1);
        let reader = || data.as_slice().chain(InterruptedOnce(false));
        stream::<io::Error>(reader(), |_| Ok(())).unwrap();
        let err = stream::<io::Error>(reader().chain(&[42][..]), |_| Ok(())).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
    }

    #[test]
    fn rejects_incomplete_or_unsafe_light_data() {
        let data = fixture(true, 1);
        for end in 0..data.len() {
            assert!(stream::<io::Error>(&data[..end], |_| Ok(())).is_err());
        }
        for (offset, word) in [
            (8, 4097),
            (12, 0),
            (16, f32::NAN.to_bits()),
            (20, 0),
            (24, 0x7c00),
            (42, f32::INFINITY.to_bits()),
            (74, f32::NAN.to_bits()),
        ] {
            let mut bad = data.clone();
            bad[offset..offset + 4].copy_from_slice(&word.to_le_bytes());
            assert!(
                stream::<io::Error>(&bad[..], |_| panic!("invalid record reached consumer"))
                    .is_err()
            );
        }
    }
}
