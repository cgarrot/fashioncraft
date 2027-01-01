//! Offline cloth preview, not a simulator or manufacturing export.
//! `cargo run --locked --no-default-features -j 2 --example visual_preview -- saved.fcraft new.obj 2 --smooth`
//! Requires a valid saved drape. No avatar, trims, materials or texture atlas.

use clap::Parser;
use fashioncraft::{
    document, fcraft,
    visual_mesh::{MAX_LEVEL, VisualMesh},
};
use std::{
    error::Error,
    io::{BufWriter, Write},
    path::{Path, PathBuf},
};

/// Export a visual-only OBJ from a trusted local FashionCraft archive.
#[derive(Parser)]
struct Args {
    /// Saved .fcraft with a verified position cache.
    input: PathBuf,
    /// New .obj file. Existing files are never replaced.
    output: PathBuf,
    /// Refinements (0 = original, each step multiplies triangle count by four).
    #[arg(value_parser = clap::value_parser!(u8).range(0..=i64::from(MAX_LEVEL)))]
    level: u8,
    /// Gently round interior edges; this may change apparent clearance.
    #[arg(long)]
    smooth: bool,
}

fn main() -> Result<(), Box<dyn Error>> {
    export(Args::parse())
}

fn export(args: Args) -> Result<(), Box<dyn Error>> {
    if !fcraft::is_archive_path(&args.input) || !args.input.is_file() {
        return Err("Input must be an existing local .fcraft file".into());
    }
    if !args
        .output
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("obj"))
    {
        return Err("Output must be a new .obj file".into());
    }
    if args.output.try_exists()? {
        return Err(format!("Refusing to overwrite {}", args.output.display()).into());
    }

    // Use the archive reader's signature/size checks and clean up extracted
    // assets on exit. No need to build the avatar or a simulation scene.
    let scratch = document::tempdir()?;
    let opened = fcraft::open_in(&args.input, scratch.path())?;
    for warning in opened.warnings {
        eprintln!("Warning: {warning}");
    }
    let project = opened.project;
    if project.version != 1 {
        return Err("Unsupported fitting project version".into());
    }
    let state = project
        .state
        .as_ref()
        .ok_or("No valid saved drape; simulate and save the project first")?;
    let garment = project.template.compile()?;
    let visual = VisualMesh::new(&garment, args.level)?;
    let points = visual.positions(&state.x, args.smooth)?;

    // Stream garment::export::obj's v/vt and per-panel group convention,
    // without synthesizing a physical garment or buffering a whole OBJ string.
    let directory = args
        .output
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut file = tempfile::NamedTempFile::new_in(directory)?;
    {
        let mut out = BufWriter::new(&mut file);
        writeln!(
            out,
            "# FashionCraft visual preview; metres; Y up; UV=local rest pattern metres"
        )?;
        writeln!(out, "# level={} smooth={}", args.level, args.smooth)?;
        for p in &points {
            writeln!(out, "v {} {} {}", p.x, p.y, p.z)?;
        }
        for uv in visual.uv() {
            writeln!(out, "vt {} {}", uv.x, uv.y)?;
        }
        writeln!(out, "s 1")?;
        for (panel, faces) in visual.panels() {
            writeln!(out, "g {panel}")?;
            for face in faces {
                let [a, b, c] = face.map(|i| i + 1);
                writeln!(out, "f {a}/{a} {b}/{b} {c}/{c}")?;
            }
        }
        out.flush()?;
    }
    // The early existence check is only for convenience; enforce no-clobber
    // here too, even if another writer created the output during subdivision.
    file.persist_noclobber(&args.output)?;
    println!(
        "Physical: {} vertices, {} triangles; preview: {} vertices, {} triangles -> {}",
        state.x.len(),
        garment.mesh.triangles.len(),
        points.len(),
        visual.triangles().len(),
        args.output.display()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use fashioncraft::{fitting::FittingProject, garment::GarmentTemplate};
    use std::fs;

    #[test]
    fn archive_to_new_obj_uses_saved_positions_and_never_overwrites() {
        let dir = document::tempdir().unwrap();
        let avatar = dir.path().join("triangle.obj");
        fs::write(&avatar, "v 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 3\n").unwrap();
        let mut project = FittingProject::empty(avatar);
        project.template = GarmentTemplate::two_panel_demo();
        let input = dir.path().join("saved.fcraft");
        let output = dir.path().join("new.obj");
        let args = || Args {
            input: input.clone(),
            output: output.clone(),
            level: 1,
            smooth: true,
        };
        project.save(&input).unwrap();
        assert!(export(args()).is_err());
        assert!(!output.exists());

        let g = project.template.compile().unwrap();
        let mut state = g.initial_state;
        state.x[0].z = 0.125;
        project.state = Some(state);
        project.save(&input).unwrap();
        let saved = fs::read(&input).unwrap();
        export(args()).unwrap();
        let obj = fs::read_to_string(&output).unwrap();
        let (vertices, faces, corners) = fashioncraft::avatar_look::obj_with_uvs(&obj).unwrap();
        assert!(
            obj.lines()
                .find(|s| s.starts_with("v "))
                .unwrap()
                .ends_with(" 0.125")
        );
        assert_eq!(
            vertices,
            obj.lines().filter(|s| s.starts_with("vt ")).count()
        );
        assert_eq!(faces.len(), 4 * g.mesh.triangles.len());
        assert_eq!(corners.len(), faces.len());
        assert!(obj.lines().any(|s| s == "g left"));
        assert!(obj.lines().any(|s| s == "g right"));
        assert!(export(args()).is_err());
        assert_eq!(fs::read_to_string(output).unwrap(), obj);
        assert_eq!(fs::read(input).unwrap(), saved);
    }
}
