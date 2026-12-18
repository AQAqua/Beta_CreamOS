use std::{env, fs, path::PathBuf};

fn main() {
    println!("cargo:rerun-if-env-changed=CREAMOS_ISO_ARTIFACT_DIR");

    let out_dir = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo did not provide OUT_DIR"));
    let kernel = PathBuf::from(
        env::var_os("CARGO_BIN_FILE_CREAM_KERNEL_cream-kernel")
            .expect("Cargo did not provide the bare-metal kernel artifact"),
    );
    let image = out_dir.join("creamos-kernel.img");

    bootloader::BiosBoot::new(&kernel)
        .create_disk_image(&image)
        .expect("failed to create the bootable CreamOS kernel image");

    if let Some(artifact_dir) = env::var_os("CREAMOS_ISO_ARTIFACT_DIR") {
        let artifact_dir = PathBuf::from(artifact_dir);
        fs::create_dir_all(&artifact_dir).expect("failed to create ISO artifact directory");

        fs::copy(&image, artifact_dir.join("creamos-kernel.img"))
            .expect("failed to copy the BIOS kernel image");

        let uefi_files = out_dir.join("creamos-uefi-files");
        let mut uefi_boot = bootloader::UefiBoot::new(&kernel);
        uefi_boot.set_boot_config(&bootloader::BootConfig::default());
        uefi_boot
            .create_pxe_tftp_folder(&uefi_files)
            .expect("failed to create UEFI kernel boot files");

        fs::copy(
            uefi_files.join("bootloader"),
            artifact_dir.join("CREAMOS.EFI"),
        )
        .expect("failed to export the UEFI bootloader");
        for file in ["boot.json", "kernel-x86_64"] {
            fs::copy(uefi_files.join(file), artifact_dir.join(file))
                .expect("failed to export UEFI kernel boot files");
        }

        bootloader::UefiBoot::new(&kernel)
            .create_disk_image(&artifact_dir.join("creamos-kernel-uefi.img"))
            .expect("failed to create the standalone UEFI kernel image");

        bootloader::DiskImageBuilder::new(kernel.clone())
            .set_boot_config(&bootloader::BootConfig::default())
            .create_uefi_fat_partition(&artifact_dir.join("creamos-uefi-boot.img"))
            .expect("failed to create the UEFI El Torito boot image");

        for file in [
            "CREAMOS.EFI",
            "boot.json",
            "kernel-x86_64",
            "creamos-kernel.img",
            "creamos-kernel-uefi.img",
            "creamos-uefi-boot.img",
        ] {
            assert!(
                artifact_dir.join(file).is_file(),
                "missing ISO boot artifact: {file}"
            );
        }
    }

    println!("cargo:rustc-env=CREAMOS_KERNEL_IMAGE={}", image.display());
}
