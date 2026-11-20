//! Writes the 12 starter-kit WAVs into `assets/kit/`.

fn main() -> std::io::Result<()> {
    let out = rdaw_kit_gen::kit_dir();
    rdaw_kit_gen::generate(&out)?;
    println!(
        "wrote {} kit WAVs to {}",
        rdaw_kit_gen::NAMES.len(),
        out.display()
    );
    Ok(())
}
