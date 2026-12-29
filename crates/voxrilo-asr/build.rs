//! Builds the pinned whisper.cpp statically, plus a small C shim so that no
//! large C structs cross the FFI boundary.

use std::{env, path::PathBuf};

fn main() {
    let root = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap()).join("../..");
    let source = root.join("third_party/whisper.cpp");
    println!("cargo:rerun-if-changed=shim.cpp");
    println!(
        "cargo:rerun-if-changed={}",
        source.join("CMakeLists.txt").display()
    );
    assert!(
        source.join("CMakeLists.txt").exists(),
        "whisper.cpp is missing. Run scripts/fetch-whisper.sh first."
    );
    use_visual_studio_cmake();

    let mut config = cmake::Config::new(&source);
    config
        .profile("Release")
        .define("BUILD_SHARED_LIBS", "OFF")
        .define("WHISPER_BUILD_TESTS", "OFF")
        .define("WHISPER_BUILD_EXAMPLES", "OFF")
        .define("WHISPER_BUILD_SERVER", "OFF")
        // Never tune for the build machine: the binary must run elsewhere.
        // The baseline is AVX2, checked at run time before the model loads.
        .define("GGML_NATIVE", "OFF")
        // OpenMP would add a runtime DLL; ggml has its own thread pool.
        .define("GGML_OPENMP", "OFF")
        .define("GGML_CCACHE", "OFF");
    if env::var("CARGO_CFG_TARGET_ARCH").as_deref() == Ok("x86_64") {
        // ggml leaves these out if SOURCE_DATE_EPOCH is set, as package builds
        // do, which makes recognition many times slower.
        for set in ["SSE42", "AVX", "AVX2", "BMI2", "FMA", "F16C"] {
            config.define(format!("GGML_{set}"), "ON");
        }
    }
    let windows = env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows");
    let linux = env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("linux");
    let vulkan =
        ((windows || linux) && env::var_os("CARGO_FEATURE_GPU").is_some()).then(vulkan_sdk);
    if let Some(sdk) = &vulkan {
        // SAFETY: build scripts are single-threaded at this point.
        unsafe { env::set_var("VULKAN_SDK", sdk) };
        config
            .define("GGML_VULKAN", "ON")
            .define("CMAKE_PREFIX_PATH", sdk);
        if linux {
            // `shim.cpp` loads the library itself, so there is nothing to link.
            config
                .define("Vulkan_INCLUDE_DIR", sdk.join("include"))
                .define("Vulkan_LIBRARY", "unused");
        }
    }
    let macos = env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos");
    let apple_chip = macos && env::var("CARGO_CFG_TARGET_ARCH").as_deref() == Ok("aarch64");
    let metal = apple_chip && env::var_os("CARGO_FEATURE_GPU").is_some();
    if macos {
        config
            .define("GGML_METAL", if metal { "ON" } else { "OFF" })
            // The shaders travel inside the program.
            .define("GGML_METAL_EMBED_LIBRARY", "ON")
            .define("GGML_ACCELERATE", "ON")
            .define("GGML_BLAS", "OFF");
    }
    if apple_chip {
        // What the first Apple chip can do.
        config.define("GGML_CPU_ARM_ARCH", "armv8.2-a+dotprod+fp16");
    }
    let static_crt =
        env::var("CARGO_CFG_TARGET_FEATURE").is_ok_and(|f| f.split(',').any(|f| f == "crt-static"));
    if windows {
        let runtime = if static_crt {
            "MultiThreaded"
        } else {
            "MultiThreadedDLL"
        };
        config
            .define("CMAKE_POLICY_DEFAULT_CMP0091", "NEW")
            .define("CMAKE_MSVC_RUNTIME_LIBRARY", runtime)
            // The cmake crate replaces the Release flags and loses optimization,
            // which makes recognition many times slower.
            .define("CMAKE_C_FLAGS_RELEASE", "/O2 /Ob2 /DNDEBUG")
            .define("CMAKE_CXX_FLAGS_RELEASE", "/O2 /Ob2 /DNDEBUG");
    }
    // The shader build nests deeply and would pass the Windows path limit of
    // 260 characters inside OUT_DIR, so it goes next to the profile's output.
    let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap());
    if let Some(profile) = out_dir.ancestors().nth(3) {
        config.out_dir(profile.join(if vulkan.is_some() { "wg" } else { "wc" }));
    }
    let out = config.build();

    let mut shim = cc::Build::new();
    shim.cpp(true);
    if vulkan.is_some() {
        shim.define("VOXRILO_GPU", None);
    }
    if metal {
        shim.define("VOXRILO_METAL", None);
    }
    shim.file("shim.cpp")
        .include(source.join("include"))
        .include(source.join("ggml/include"))
        .compile("voxrilo_shim");

    println!(
        "cargo:rustc-link-search=native={}",
        out.join("lib").display()
    );
    println!(
        "cargo:rustc-link-search=native={}",
        out.join("lib64").display()
    );
    for lib in ["whisper", "ggml", "ggml-cpu", "ggml-base"] {
        println!("cargo:rustc-link-lib=static={lib}");
    }
    if let Some(sdk) = &vulkan {
        println!("cargo:rustc-link-lib=static=ggml-vulkan");
        if windows {
            println!(
                "cargo:rustc-link-search=native={}",
                sdk.join("Lib").display()
            );
            println!("cargo:rustc-link-lib=vulkan-1");
            println!("cargo:rustc-link-lib=delayimp");
        }
    }
    if linux {
        // After the libraries that need it.
        println!("cargo:rustc-link-lib=stdc++");
    }
    if metal {
        println!("cargo:rustc-link-lib=static=ggml-metal");
        for framework in ["Foundation", "Metal", "MetalKit"] {
            println!("cargo:rustc-link-lib=framework={framework}");
        }
        // Asks for the version of macOS at run time, which is in a library
        // that clang links by itself, but Rust does not.
        println!(
            "cargo:rustc-link-search=native={}",
            clang_folder().join("lib/darwin").display()
        );
        println!("cargo:rustc-link-lib=clang_rt.osx");
    }
    if macos {
        println!("cargo:rustc-link-lib=framework=Accelerate");
    }
    if windows {
        println!("cargo:rustc-link-lib=advapi32");
    }
}

fn clang_folder() -> PathBuf {
    let output = std::process::Command::new("clang")
        .arg("--print-resource-dir")
        .output()
        .expect("clang is missing. Install the Xcode command line tools.");
    PathBuf::from(String::from_utf8_lossy(&output.stdout).trim())
}

/// The newest installed Vulkan SDK.
fn vulkan_sdk() -> PathBuf {
    println!("cargo:rerun-if-env-changed=VULKAN_SDK");
    if let Some(sdk) = env::var_os("VULKAN_SDK") {
        return sdk.into();
    }
    // The installer sets the variable only for programs started later.
    let versions = std::fs::read_dir("C:/VulkanSDK")
        .into_iter()
        .flatten()
        .flatten();
    versions.map(|entry| entry.path()).max().expect(
        "The Vulkan SDK is missing. Install it, or build with --no-default-features \
         to run on the processor only.",
    )
}

/// Visual Studio ships CMake without putting it on PATH.
fn use_visual_studio_cmake() {
    println!("cargo:rerun-if-env-changed=CMAKE");
    let on_path = env::split_paths(&env::var_os("PATH").unwrap_or_default())
        .any(|p| p.join("cmake.exe").exists() || p.join("cmake").exists());
    if env::var_os("CMAKE").is_some() || on_path {
        return;
    }
    for base in ["ProgramFiles", "ProgramFiles(x86)"] {
        for edition in ["BuildTools", "Community", "Professional", "Enterprise"] {
            let Some(base) = env::var_os(base) else {
                continue;
            };
            let cmake = PathBuf::from(base)
                .join("Microsoft Visual Studio/2022")
                .join(edition)
                .join("Common7/IDE/CommonExtensions/Microsoft/CMake/CMake/bin/cmake.exe");
            if cmake.exists() {
                // SAFETY: build scripts are single-threaded at this point.
                unsafe { env::set_var("CMAKE", cmake) };
                return;
            }
        }
    }
}
