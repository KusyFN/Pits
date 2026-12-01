# The kernel variants, built by kernel/build.sh from the sources pinned in
# kernel/source.env (ADR 0006, ADR 0040). Nix fetches the trees; build.sh
# patches, configures and builds them as it does for `just kernel`.
{ pkgs, firmware }:
let
  inherit (pkgs) lib;

  # The pins, read from source.env so that there is one place to move them.
  pin =
    name:
    let
      m = builtins.match ".*\n${name}=([^\n]*)\n.*" (builtins.readFile ../kernel/source.env);
    in
    if m == null then throw "kernel/source.env has no ${name}" else builtins.head m;
  linuxTag = pin "LINUX_TAG";
  linuxVersion = lib.removePrefix "v" linuxTag;
  debianBase = pin "DEBIAN_BASE";

  # kernel.org's tarball of LINUX_TAG, which is LINUX_BASE's tree. Moving the
  # pin changes the URL; the build then fails until this hash is updated.
  linuxTarball = pkgs.fetchurl {
    url = "https://cdn.kernel.org/pub/linux/kernel/v${lib.versions.major linuxVersion}.x/linux-${linuxVersion}.tar.xz";
    hash = "sha256-dOmapeYOJC4KFl/tjLLqDQVL96QB8Bhh1APXVzNFZhM=";
  };
  # Debian's packaging at DEBIAN_BASE, for its patch series.
  debianTree = pkgs.fetchzip {
    name = "linux-debian-${debianBase}";
    url = "https://salsa.debian.org/kernel-team/linux/-/archive/${debianBase}/linux-${debianBase}.tar.gz";
    hash = "sha256-U0mkL3hTXUK5QrAZNZI+mtsXGird3dtwhz9CoJXO6Hk=";
  };

  src = lib.fileset.toSource {
    root = ../.;
    fileset = ../kernel;
  };

  armCross = pkgs.pkgsCross.armv7l-hf-multiplatform.buildPackages;
  arm64Cross = pkgs.pkgsCross.aarch64-multiplatform.buildPackages;

  # The development shell's kernel tools (flake.nix).
  tools = with pkgs; [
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
    git
    dpkg
    cpio
    xz
    zstd
    python3
  ];

  # Runs kernel/build.sh in a copy of the checkout with a fresh tree.
  # KERNEL_REV stands in for the last commit to kernel/, which a build
  # outside git doesn't know: n<hash of kernel/>.
  run = variant: env: ''
    mkdir -p work/blobs
    cp -r ${src}/kernel work/kernel
    chmod -R u+w work
    ln -s ${firmware} work/blobs/firmware
    tar -xf ${linuxTarball} -C "$TMPDIR"
    export LINUX_TREE=$TMPDIR/linux-${linuxVersion} DEBIAN_TREE=${debianTree}
    export KERNEL_REV=n${builtins.substring 11 7 "${src}"}
    ${env} bash work/kernel/build.sh ${variant}
  '';

  # What each variant's build directory holds that a boot image or a test
  # reads, at the same paths as under build/kernel*/.
  outputs = {
    device = [
      "arch/arm/boot/zImage"
      "arch/arm/boot/dts/mediatek/mt8163-*.dtb"
    ];
    qemu = [ "arch/arm/boot/zImage" ];
    qemu-arm64 = [ "arch/arm64/boot/Image" ];
    mt8516 = [
      "arch/arm64/boot/Image"
      "arch/arm64/boot/Image.gz"
      "arch/arm64/boot/dts/mediatek/mt8516-amazon-donut.dtb"
    ];
    mt8519 = [
      "arch/arm/boot/zImage"
      "arch/arm/boot/dts/mediatek/cannoli-*.dtb"
    ];
    x86 = [ "arch/x86/boot/bzImage" ];
  };
  dirs = {
    device = "kernel";
    qemu = "kernel-qemu";
    qemu-arm64 = "kernel-qemu-arm64";
    mt8516 = "kernel-mt8516";
    mt8519 = "kernel-mt8519";
    x86 = "kernel-x86";
  };

  kernel =
    variant:
    pkgs.stdenv.mkDerivation {
      pname = "pinna-kernel-${variant}";
      version = linuxVersion;
      dontUnpack = true;
      nativeBuildInputs = tools;
      buildPhase = run variant "";
      # The device variant's package goes to mkosi (build/debs/).
      installPhase = ''
        cd work/build/${dirs.${variant}}
        for f in ${toString outputs.${variant}} .config System.map; do
          install -Dm0644 "$f" "$out/$f"
        done
      ''
      + lib.optionalString (variant == "device") ''
        install -Dm0644 -t $out/debs ../debs/linux-image-*.deb
      '';
      dontFixup = true;
    };
in
{
  kernels = lib.mapAttrs (variant: _: kernel variant) dirs;

  # `just kernel-config`: every variant's configuration assertions, no build.
  kernel-config = pkgs.stdenv.mkDerivation {
    name = "pinna-kernel-config";
    dontUnpack = true;
    nativeBuildInputs = tools;
    buildPhase = lib.concatMapStrings (variant: ''
      rm -rf work "$TMPDIR/linux-${linuxVersion}"
      ${run variant "CHECK_ONLY=1"}
    '') (builtins.attrNames dirs);
    installPhase = "touch $out";
  };
}
