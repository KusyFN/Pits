{
  description = "Pinna — an open, local-first voice satellite OS for the Amazon Echo (2nd gen) family";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
    # The Rust toolchain that rust-toolchain.toml names, for the Nix builds.
    rust-overlay = {
      url = "github:oxalica/rust-overlay";
      inputs.nixpkgs.follows = "nixpkgs";
    };
    crane.url = "github:ipetkov/crane";
  };

  outputs =
    {
      nixpkgs,
      rust-overlay,
      crane,
      ...
    }:
    let
      system = "x86_64-linux";
      pkgs = nixpkgs.legacyPackages.${system};
      # Every part of a release but the Debian root and the signing (ADR 0040).
      # A pure build compiles in keys/release.pub and reports the workspace
      # version; the release workflow sets PINNA_VERSION, and for a dry run
      # PINNA_RELEASE_PUB, and builds with --impure.
      pinna = import ./nix {
        inherit pkgs crane;
        rustOverlay = rust-overlay;
        version = builtins.getEnv "PINNA_VERSION";
        releasePub =
          let
            p = builtins.getEnv "PINNA_RELEASE_PUB";
          in
          if p == "" then null else /. + p;
      };
      # The root filesystem's build: apt/dpkg and the Debian keyring
      # bootstrap mkosi's Debian tools tree.
      imageTools = with pkgs; [
        mkosi
        apt
        gnupg
        debian-archive-keyring
        erofs-utils
        e2fsprogs
        dosfstools
        mtools
        dpkg
        cpio
        xz
        zstd
        util-linux
        gptfdisk
      ];
      # mkosi bootstraps its tools tree with the host's keyring; NixOS has none
      # in /usr/share.
      keyringsHook = "export PINNA_DEBIAN_KEYRINGS=${pkgs.debian-archive-keyring}/share/keyrings";
      # Cross toolchains for the ARM32 kernel and the arm64 one (ADR 0031).
      armCross = pkgs.pkgsCross.armv7l-hf-multiplatform.buildPackages;
      arm64Cross = pkgs.pkgsCross.aarch64-multiplatform.buildPackages;
    in
    {
      packages.${system} = pinna.packages;
      checks.${system} = pinna.checks;

      devShells.${system} = {
        default = pkgs.mkShell {
          packages =
            with pkgs;
            [
              # task runner + rust (toolchain pinned by rust-toolchain.toml)
              just
              rustup
              cargo-zigbuild
              zig
              cargo-nextest
              protobuf
              buf

              # veritysetup: cross-checks pinna-image's dm-verity hash tree
              cryptsetup

              # kernel build — gcc 15 (gcc 16 is untested against the kernel tree)
              armCross.gcc15
              armCross.binutils
              arm64Cross.gcc15
              arm64Cross.binutils
              gnumake
              flex
              bison
              bc
              perl
              openssl
              dtc
              kmod
              elfutils
              pkg-config
              rsync

              # device + VM
              android-tools
              qemu

              # tests (aioesphomeapi, onnxruntime parity)
              python3
              uv

              # dashboard and website (build time only; nothing runs Node on the device)
              nodejs_24
            ]
            ++ imageTools;

          shellHook = ''
            export CROSS_COMPILE_ARM=armv7l-unknown-linux-gnueabihf-
            ${keyringsHook}
            # cargo-zigbuild writes into zig's lib dir; the store copy is read-only.
            zig_lib="''${XDG_CACHE_HOME:-$HOME/.cache}/pinna/zig-lib-${pkgs.zig.version}"
            if [ ! -d "$zig_lib" ]; then
              mkdir -p "$(dirname "$zig_lib")"
              cp -r --no-preserve=mode "${pkgs.zig}/lib/zig" "$zig_lib.tmp" && mv "$zig_lib.tmp" "$zig_lib"
            fi
            export ZIG_LIB_DIR="$zig_lib"
          '';
        };

        # What the release workflow runs on its runner (ADR 0040): mkosi for the
        # root and just for the release files. Nix builds the rest.
        release = pkgs.mkShell {
          packages = [ pkgs.just ] ++ imageTools;
          shellHook = keyringsHook;
        };
      };

      formatter.${system} = pkgs.nixfmt-rfc-style;
    };
}
