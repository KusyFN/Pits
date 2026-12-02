# Every part of a release but the Debian root and the signing, and the
# checks that need no hardware (ADR 0040). The images are put together by the
# same scripts and justfile recipes as without Nix, in a copy of the
# checkout where the built parts are where those expect them.
{
  pkgs,
  crane,
  rustOverlay,
  version,
  releasePub,
}:
let
  inherit (pkgs) lib;

  fetched = import ./fetched.nix { inherit pkgs; };
  inherit
    (import ./kernel.nix {
      inherit pkgs;
      inherit (fetched) firmware;
    })
    kernels
    kernel-config
    ;
  rust = import ./rust.nix {
    inherit
      pkgs
      crane
      rustOverlay
      version
      releasePub
      ;
  };
  web = import ./web.nix { inherit pkgs; };
  inherit (rust.packages)
    rust-arm
    rust-x86
    pinna-init-arm
    pinna-init-x86
    pinna-bootctl-arm
    ladspa
    ;
  inherit (web) dashboard;

  sourceWith =
    files:
    lib.fileset.toSource {
      root = ../.;
      fileset = lib.fileset.unions files;
    };

  # A justfile recipe without its dependencies, in a copy of the checkout
  # with the given files, using the host tools built here instead of
  # `cargo run`. Copies (cp -r, then writable) keep the executable bits.
  recipe =
    {
      name,
      files ? [ ],
      env ? { },
      setup ? "",
      run,
      nativeBuildInputs ? [ ],
      install,
    }:
    pkgs.stdenv.mkDerivation (
      env
      // {
        inherit name;
        src = sourceWith ([ ../justfile ] ++ files);
        nativeBuildInputs = [ pkgs.just ] ++ nativeBuildInputs;
        buildPhase = ''
          runHook preBuild
          chmod -R u+w .
          ${setup}
          ${run}
          runHook postBuild
        '';
        installPhase = install;
        dontFixup = true;
      }
    );

  place = from: to: ''
    mkdir -p "$(dirname ${to})"
    cp -r ${from} ${to}
    chmod -R u+w ${to}
  '';

  # `just wmt`: the static MT8163 WMT helpers.
  wmt = recipe {
    name = "pinna-wmt";
    files = [ ../tools/wmt ];
    nativeBuildInputs = [ pkgs.zig ];
    setup = "export HOME=$TMPDIR ZIG_GLOBAL_CACHE_DIR=$TMPDIR/zig-cache";
    run = "just --no-deps wmt";
    install = "cp -r build/wmt $out";
  };

  # `just initramfs` / `just initramfs-x86`: pinna-init and busybox.
  initramfs =
    init: busybox:
    pkgs.runCommand "pinna-initramfs" { } ''
      mkdir -p $out
      ${rust-x86}/bin/pinna-bootimg initramfs --init ${init}/bin/pinna-init \
        --busybox ${busybox} --out $out/initramfs.cpio
    '';
  initramfs-arm = initramfs pinna-init-arm "${fetched.busybox}/busybox-armhf";
  initramfs-x86 = initramfs pinna-init-x86 "${fetched.busybox}/busybox-amd64";

  # A boot image recipe (bootimg, bootimg-mt8516, fit) with its kernel and
  # the armv7 initramfs in build/.
  bootRecipe =
    name: kernelDir: kernel: out:
    recipe {
      name = "pinna-${name}";
      env.PINNA_BOOTIMG = "${rust-x86}/bin/pinna-bootimg";
      setup = ''
        ${place kernel "build/${kernelDir}"}
        cp ${initramfs-arm}/initramfs.cpio build/initramfs.cpio
      '';
      run = "just --no-deps ${name}";
      install = "install -Dm0644 -t $out build/${out}";
    };

  # `scripts/assemble-rootfs-extra.sh`: the tree mkosi copies onto the root,
  # from the parts built here. PINNA_RELEASE=1: it carries nothing of an
  # owner, and the models must be there (ADR 0015).
  rootfsExtra =
    arch:
    let
      arm = arch == "armv7";
      target = if arm then "armv7-unknown-linux-musleabihf" else "x86_64-unknown-linux-musl";
      gnu = if arm then "armv7-unknown-linux-gnueabihf" else "x86_64-unknown-linux-gnu";
      out = if arm then "rootfs-extra" else "rootfs-extra-x86";
    in
    recipe {
      name = "pinna-${out}";
      files = [
        ../scripts/assemble-rootfs-extra.sh
      ]
      ++ lib.optional (!arm) ../mkosi/vm.extra;
      setup = ''
        ${place "${if arm then rust-arm else rust-x86}/bin" "target/${target}/release"}
        ${place "${ladspa}/lib/${gnu}" "target/${gnu}/release"}
        ${place dashboard "dashboard/dist"}
        ${place fetched.models "blobs/models"}
      ''
      + lib.optionalString arm ''
        ${place fetched.firmware "blobs/firmware"}
        ${place wmt "build/wmt"}
      '';
      # The script looks for the WMT helpers with compgen, which only
      # bashInteractive has.
      nativeBuildInputs = [ pkgs.bashInteractive ];
      run = "PINNA_RELEASE=1 bash scripts/assemble-rootfs-extra.sh --arch ${arch}";
      install = "cp -r build/${out} $out";
    };

  packages = {
    inherit
      rust-arm
      rust-x86
      pinna-init-arm
      pinna-init-x86
      pinna-bootctl-arm
      ladspa
      dashboard
      wmt
      initramfs-arm
      initramfs-x86
      ;
    inherit (fetched) firmware models busybox;
    bootimg = bootRecipe "bootimg" "kernel" kernels.device "pinna-boot.img";
    bootimg-mt8516 = bootRecipe "bootimg-mt8516" "kernel-mt8516" kernels.mt8516 "pinna-boot-mt8516.img";
    fit = bootRecipe "fit" "kernel-mt8519" kernels.mt8519 "pinna-boot-mt8519.itb";
    rootfs-extra = rootfsExtra "armv7";
    rootfs-extra-x86 = rootfsExtra "x86_64";
  }
  // lib.mapAttrs' (variant: kernel: lib.nameValuePair "kernel-${variant}" kernel) kernels;
in
{
  packages = packages // {
    # What the release workflow needs besides the root (ADR 0040): mkosi's
    # extra tree and kernel package, the boot images, pinna-bootctl for the
    # Echo Dot (5th gen)'s installer, and pinna-image.
    release-parts = pkgs.linkFarm "pinna-release-parts" {
      rootfs-extra = packages.rootfs-extra;
      debs = "${kernels.device}/debs";
      "pinna-boot.img" = "${packages.bootimg}/pinna-boot.img";
      "pinna-boot-mt8519.itb" = "${packages.fit}/pinna-boot-mt8519.itb";
      pinna-bootctl = "${pinna-bootctl-arm}/bin/pinna-bootctl";
      # Seals the root and writes the manifest, with the same key compiled in.
      pinna-image = "${rust-x86}/bin/pinna-image";
    };
  };

  checks = rust.checks // {
    inherit kernel-config;
    inherit (web) web-check updates-test;
    # `just bootimg-roundtrip`, on the boot image built here.
    bootimg-roundtrip = pkgs.runCommand "pinna-bootimg-roundtrip" { } ''
      ${rust-x86}/bin/pinna-bootimg roundtrip ${packages.bootimg}/pinna-boot.img
      touch $out
    '';
  };
}
