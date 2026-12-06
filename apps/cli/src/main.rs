use ar_auth::AuthService;
use ar_camera::CameraIntrinsics;
use ar_core::{PlatformConfig, RoleName};
use ar_database::Database;
use ar_export::{ExportFormat, export_mesh};
use ar_gaussian_splat::SplatTrainConfig;
use ar_image_to_3d::{ImageTo3dConfig, reconstruct_image_to_3d};
use ar_inference::ModelRegistry;
use ar_mesh::{generate_text_mesh, load_mesh_bytes, optimize_mesh_cache, simplify_qem};
use ar_qrcode::{QrEcLevel, QrRenderOptions, decode_qr_png, generate_qr_code};
use ar_reconstruction::reconstruct_gaussian_splat_from_views;
use ar_sfm::{InputView, run_incremental_sfm};
use ar_vision::GrayImageF32;
use std::env;
use std::path::Path;
use tracing_subscriber::EnvFilter;

fn print_usage() {
    eprintln!(
        "AR Platform CLI (ar-cli)
USAGE:
  ar-cli migrate
  ar-cli create-admin <email> <username> <password>
  ar-cli models verify
  ar-cli qr generate <url> <out.png> [--svg <out.svg>] [--fg #0F172A] [--bg #FFFFFF] [--ec H] [--logo <logo.png>]
  ar-cli mesh inspect <input>
  ar-cli mesh convert <input> <output.(glb|gltf|obj|stl|ply|usdz)>
  ar-cli mesh optimize <input> <output.(glb|usdz)> [--tris 8000]
  ar-cli text <text> <out.glb> [--usdz <out.usdz>]
  ar-cli image-to-3d <image> <out.glb> [--usdz <out.usdz>]
  ar-cli sfm <img1> <img2> [img3...]
  ar-cli splat-train <out.spz> <img1> <img2> [img3...] [--ply <out.ply>]"
    );
}

fn export_fmt_from_path(path: &str) -> anyhow::Result<ExportFormat> {
    let ext = Path::new(path)
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_lowercase();
    match ext.as_str() {
        "glb" => Ok(ExportFormat::Glb),
        "gltf" => Ok(ExportFormat::Gltf),
        "obj" => Ok(ExportFormat::Obj),
        "stl" => Ok(ExportFormat::Stl),
        "ply" => Ok(ExportFormat::Ply),
        "usdz" => Ok(ExportFormat::Usdz),
        other => anyhow::bail!("unsupported export format: .{other}"),
    }
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::from_default_env().add_directive("warn".parse()?))
        .init();

    let args: Vec<String> = env::args().collect();
    if args.len() < 2 {
        print_usage();
        return Ok(());
    }

    let cfg = PlatformConfig::from_env();

    match args[1].as_str() {
        "migrate" => {
            let db = Database::connect(&cfg.database_url, cfg.db_max_connections).await?;
            db.migrate().await?;
            println!(
                "Database migrations & RBAC seed complete ({})",
                cfg.database_url
            );
        }
        "create-admin" => {
            let email = args
                .get(2)
                .ok_or_else(|| anyhow::anyhow!("missing <email>"))?
                .trim()
                .to_lowercase();
            let username = args
                .get(3)
                .ok_or_else(|| anyhow::anyhow!("missing <username>"))?
                .trim()
                .to_string();
            let password = args
                .get(4)
                .ok_or_else(|| anyhow::anyhow!("missing <password>"))?;
            let db = Database::connect(&cfg.database_url, cfg.db_max_connections).await?;
            db.migrate().await?;
            if let Some(existing) = db.find_user_by_email(&email).await? {
                println!(
                    "User already exists: id={} email={} username={}",
                    existing.id, existing.email, existing.username
                );
            } else if let Some(existing) = db.find_user_by_email(&username.to_lowercase()).await? {
                println!(
                    "User already exists: id={} email={} username={}",
                    existing.id, existing.email, existing.username
                );
            } else {
                let pw_hash = AuthService::hash_password(password)?;
                let created = db
                    .create_user(&email, &username, &pw_hash, &username, RoleName::Admin)
                    .await?;
                println!(
                    "Created admin user: id={} email={} username={} roles={:?}",
                    created.id, created.email, created.username, created.roles
                );
            }
        }
        "models" if args.get(2).map(|s| s.as_str()) == Some("verify") => {
            let registry =
                ModelRegistry::load_from_dir(&cfg.models_dir, cfg.allow_unverified_models)?;
            let report = registry.verify_all();
            println!("{}", serde_json::to_string_pretty(&report)?);
        }
        "qr" if args.get(2).map(|s| s.as_str()) == Some("generate") => {
            let url = args
                .get(3)
                .ok_or_else(|| anyhow::anyhow!("missing <url>"))?;
            let out_png = args
                .get(4)
                .ok_or_else(|| anyhow::anyhow!("missing <out.png>"))?;
            let mut opts = QrRenderOptions::default();
            let mut svg_out: Option<String> = None;
            let mut i = 5;
            while i < args.len() {
                match args[i].as_str() {
                    "--svg" if i + 1 < args.len() => {
                        svg_out = Some(args[i + 1].clone());
                        i += 2;
                    }
                    "--fg" if i + 1 < args.len() => {
                        opts.fg_hex = args[i + 1].clone();
                        i += 2;
                    }
                    "--bg" if i + 1 < args.len() => {
                        opts.bg_hex = args[i + 1].clone();
                        i += 2;
                    }
                    "--ec" if i + 1 < args.len() => {
                        opts.ec_level = QrEcLevel::parse(&args[i + 1]);
                        i += 2;
                    }
                    "--logo" if i + 1 < args.len() => {
                        opts.logo_png_bytes = Some(std::fs::read(&args[i + 1])?);
                        i += 2;
                    }
                    _ => i += 1,
                }
            }
            let art = generate_qr_code(url, &opts)?;
            let decoded = decode_qr_png(&art.png_bytes)?;
            std::fs::write(out_png, &art.png_bytes)?;
            if let Some(svg_p) = svg_out {
                std::fs::write(svg_p, art.svg.as_bytes())?;
            }
            println!(
                "Generated & verified QR ({}x{} modules): decoded = {}",
                art.module_count, art.module_count, decoded
            );
        }
        "mesh" if args.get(2).map(|s| s.as_str()) == Some("inspect") => {
            let input = args
                .get(3)
                .ok_or_else(|| anyhow::anyhow!("missing <input>"))?;
            let bytes = std::fs::read(input)?;
            let mesh = load_mesh_bytes(input, &bytes)?;
            println!("{}", serde_json::to_string_pretty(&mesh.stats())?);
        }
        "mesh" if args.get(2).map(|s| s.as_str()) == Some("convert") => {
            let input = args
                .get(3)
                .ok_or_else(|| anyhow::anyhow!("missing <input>"))?;
            let output = args
                .get(4)
                .ok_or_else(|| anyhow::anyhow!("missing <output>"))?;
            let bytes = std::fs::read(input)?;
            let mesh = load_mesh_bytes(input, &bytes)?;
            let fmt = export_fmt_from_path(output)?;
            let (out_bytes, report) = export_mesh(&mesh, fmt)?;
            std::fs::write(output, &out_bytes)?;
            println!("{}", serde_json::to_string_pretty(&report)?);
        }
        "mesh" if args.get(2).map(|s| s.as_str()) == Some("optimize") => {
            let input = args
                .get(3)
                .ok_or_else(|| anyhow::anyhow!("missing <input>"))?;
            let output = args
                .get(4)
                .ok_or_else(|| anyhow::anyhow!("missing <output>"))?;
            let target_tris = args
                .windows(2)
                .find(|w| w[0] == "--tris")
                .and_then(|w| w[1].parse::<usize>().ok())
                .unwrap_or(8_000);
            let bytes = std::fs::read(input)?;
            let loaded = load_mesh_bytes(input, &bytes)?;
            let dec = simplify_qem(&loaded, target_tris);
            let opt = optimize_mesh_cache(&dec, None);
            let fmt = export_fmt_from_path(output)?;
            let (out_bytes, report) = export_mesh(&opt, fmt)?;
            std::fs::write(output, &out_bytes)?;
            println!(
                "Optimized {} -> {} triangles ({} bytes)",
                loaded.indices.len() / 3,
                opt.indices.len() / 3,
                report.bytes_len
            );
        }
        "text" => {
            let text = args
                .get(2)
                .ok_or_else(|| anyhow::anyhow!("missing <text>"))?;
            let out_glb = args
                .get(3)
                .ok_or_else(|| anyhow::anyhow!("missing <out.glb>"))?;
            let mesh = generate_text_mesh(text, None, 0.2, 0.015, [0.22, 0.52, 0.96, 1.0])?;
            let (glb, _) = export_mesh(&mesh, ExportFormat::Glb)?;
            std::fs::write(out_glb, &glb)?;
            if let Some(w) = args.windows(2).find(|w| w[0] == "--usdz") {
                let (usdz, _) = export_mesh(&mesh, ExportFormat::Usdz)?;
                std::fs::write(&w[1], &usdz)?;
            }
            println!(
                "Generated AR Text mesh: {} triangles",
                mesh.indices.len() / 3
            );
        }
        "image-to-3d" => {
            let img_p = args
                .get(2)
                .ok_or_else(|| anyhow::anyhow!("missing <image>"))?;
            let out_glb = args
                .get(3)
                .ok_or_else(|| anyhow::anyhow!("missing <out.glb>"))?;
            let bytes = std::fs::read(img_p)?;
            let registry =
                ModelRegistry::load_from_dir(&cfg.models_dir, cfg.allow_unverified_models)?;
            let out = reconstruct_image_to_3d(
                &registry,
                cfg.ort_lib_path.as_deref(),
                &bytes,
                &ImageTo3dConfig::default(),
            )
            .await?;
            std::fs::write(out_glb, &out.glb_bytes)?;
            if let Some(w) = args.windows(2).find(|w| w[0] == "--usdz") {
                std::fs::write(&w[1], &out.usdz_bytes)?;
            }
            println!(
                "Image-to-3D complete (mode={}, tris={}): {}",
                out.runtime_mode,
                out.mesh.indices.len() / 3,
                out.limitations_notice
            );
        }
        "sfm" => {
            if args.len() < 4 {
                anyhow::bail!("sfm requires at least 2 image paths");
            }
            let mut views = Vec::new();
            for (idx, p) in args[2..].iter().enumerate() {
                let img = image::open(p)?;
                let gray = GrayImageF32::from_dynamic(&img);
                let intrinsics = CameraIntrinsics::from_fov(gray.width, gray.height, 60.0);
                views.push(InputView {
                    id: idx,
                    image: img,
                    gray,
                    intrinsics,
                });
            }
            let rec = run_incremental_sfm(&views)?;
            println!(
                "SfM reconstructed {} cameras, {} sparse points, mean reprojection error = {:.3} px",
                rec.cameras.len(),
                rec.points.len(),
                rec.mean_reprojection_error_px
            );
        }
        "splat-train" => {
            let out_spz = args
                .get(2)
                .ok_or_else(|| anyhow::anyhow!("missing <out.spz>"))?;
            let mut ply_out: Option<String> = None;
            let mut img_paths = Vec::new();
            let mut i = 3;
            while i < args.len() {
                if args[i] == "--ply" && i + 1 < args.len() {
                    ply_out = Some(args[i + 1].clone());
                    i += 2;
                } else {
                    img_paths.push(args[i].clone());
                    i += 1;
                }
            }
            if img_paths.len() < 2 {
                anyhow::bail!("splat-train requires at least 2 input images");
            }
            let mut views = Vec::new();
            for (idx, p) in img_paths.iter().enumerate() {
                let img = image::open(p)?;
                let gray = GrayImageF32::from_dynamic(&img);
                let intrinsics = CameraIntrinsics::from_fov(gray.width, gray.height, 60.0);
                views.push(InputView {
                    id: idx,
                    image: img,
                    gray,
                    intrinsics,
                });
            }
            let out = reconstruct_gaussian_splat_from_views(&views, &SplatTrainConfig::default())?;
            std::fs::write(out_spz, &out.spz_bytes)?;
            if let Some(p) = ply_out {
                std::fs::write(p, &out.ply_bytes)?;
            }
            println!(
                "Trained {} Gaussian splats (PSNR {:.2} dB, SSIM {:.3})",
                out.metrics.final_splats, out.metrics.psnr_db, out.metrics.ssim_approx
            );
        }
        _ => print_usage(),
    }

    Ok(())
}
