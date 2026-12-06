use ar_camera::CameraIntrinsics;
use ar_export::{ExportFormat, export_mesh};
use ar_gaussian_splat::{GaussianSplatCloud, SplatCameraTarget, SplatTrainConfig};
use ar_math::Se3;
use ar_mesh::{generate_text_mesh, simplify_qem};
use ar_qrcode::{QrRenderOptions, decode_qr_png, generate_qr_code};
use ar_sfm::SparsePoint;
use ar_vision::{GrayImageF32, extract_orb};
use criterion::{Criterion, criterion_group, criterion_main};
use image::{ImageBuffer, Luma, Rgba, RgbaImage};
use std::hint::black_box;

fn bench_qr_roundtrip(c: &mut Criterion) {
    let url = "https://ar.example.com/ar/01937c12-9a12-7f00-8000-123456789abc";
    let opts = QrRenderOptions::default();
    c.bench_function("qr_generate_and_decode_png", |b| {
        b.iter(|| {
            let art = generate_qr_code(black_box(url), &opts).unwrap();
            let decoded = decode_qr_png(&art.png_bytes).unwrap();
            black_box(decoded);
        });
    });
}

fn bench_ar_text_and_exports(c: &mut Criterion) {
    c.bench_function("ar_text_mesh_and_glb_usdz", |b| {
        b.iter(|| {
            let mesh = generate_text_mesh(
                black_box("AR CODE"),
                None,
                0.2,
                0.015,
                [0.2, 0.5, 0.95, 1.0],
            )
            .unwrap();
            let (glb, _) = export_mesh(&mesh, ExportFormat::Glb).unwrap();
            let (usdz, _) = export_mesh(&mesh, ExportFormat::Usdz).unwrap();
            black_box((glb.len(), usdz.len()));
        });
    });
}

fn bench_qem_simplification(c: &mut Criterion) {
    let rich = generate_text_mesh("BENCHMARK 3D", None, 0.25, 0.02, [0.8, 0.3, 0.2, 1.0]).unwrap();
    let target = (rich.indices.len() / 6).max(24);
    c.bench_function("mesh_qem_simplify_50pct", |b| {
        b.iter(|| {
            let sim = simplify_qem(black_box(&rich), target);
            black_box(sim.indices.len());
        });
    });
}

fn bench_orb_320x240(c: &mut Criterion) {
    let img = ImageBuffer::from_fn(320, 240, |x, y| {
        let dot = (x % 16) < 5 && (y % 16) < 5;
        Luma([if dot { 240_u8 } else { 30_u8 }])
    });
    let gray = GrayImageF32::from_gray_u8(&img);
    c.bench_function("vision_extract_orb_320x240", |b| {
        b.iter(|| {
            let kps = extract_orb(black_box(&gray), 500);
            black_box(kps.len());
        });
    });
}

fn bench_gaussian_splat_step(c: &mut Criterion) {
    let pts: Vec<SparsePoint> = (0..64)
        .map(|i| SparsePoint {
            position: [
                ((i % 8) as f32 - 3.5) * 0.12,
                ((i / 8) as f32 - 3.5) * 0.12,
                -2.0,
            ],
            color_rgb: [180, 110, 80],
            track_len: 2,
            error_px: 0.4,
        })
        .collect();
    let cam = CameraIntrinsics::from_fov(64, 48, 60.0);
    let tgt = RgbaImage::from_pixel(64, 48, Rgba([160, 100, 80, 255]));
    c.bench_function("gaussian_splat_1iter_64x48", |b| {
        b.iter(|| {
            let mut cloud = GaussianSplatCloud::from_sparse_points(&pts).unwrap();
            let metrics = cloud
                .train(
                    &[SplatCameraTarget {
                        intrinsics: cam,
                        world_to_cam: Se3::identity(),
                        target_image: &tgt,
                    }],
                    &SplatTrainConfig {
                        iterations: 1,
                        densify_interval: 10,
                        render_width: 64,
                        render_height: 48,
                        ..Default::default()
                    },
                )
                .unwrap();
            black_box(metrics.final_loss);
        });
    });
}

criterion_group!(
    benches,
    bench_qr_roundtrip,
    bench_ar_text_and_exports,
    bench_qem_simplification,
    bench_orb_320x240,
    bench_gaussian_splat_step
);
criterion_main!(benches);
