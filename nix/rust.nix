# The Rust workspace, cross-built with cargo-zigbuild for the targets the
# justfile builds (ADR 0040). crane builds the dependencies once per target,
# so a change to the workspace rebuilds only its crates.
{
  pkgs,
  crane,
  rustOverlay,
  version,
  releasePub,
}:
let
  inherit (pkgs) lib;

  toolchain = (pkgs.extend rustOverlay.overlays.default).rust-bin.fromRustupToolchainFile ../rust-toolchain.toml;
  craneLib = (crane.mkLib pkgs).overrideToolchain (_: toolchain);

  sourceWith =
    extra:
    lib.fileset.toSource {
      root = ../.;
      fileset = lib.fileset.unions (
        [
          ../Cargo.toml
          ../Cargo.lock
          ../.cargo
          ../crates
          ../vendor
          ../proto
          ../keys
        ]
        ++ extra
      );
    };
  src = sourceWith [ ];
  # pinnad's tests read the image's configuration.
  testSrc = sourceWith [ ../mkosi ];

  # cargo-zigbuild writes into zig's lib dir; the store copy is read-only
  # (as in the development shell).
  zigSetup = ''
    export HOME=$TMPDIR ZIG_GLOBAL_CACHE_DIR=$TMPDIR/zig-cache
    cp -r --no-preserve=mode ${pkgs.zig}/lib/zig "$TMPDIR/zig-lib"
    export ZIG_LIB_DIR=$TMPDIR/zig-lib
  '';
  # A dry run's throwaway key, compiled in as `just keygen` would (ADR 0015).
  keySetup = lib.optionalString (releasePub != null) ''
    install -Dm0644 ${releasePub} secrets/release.pub
  '';

  common = {
    inherit src;
    version = "0.1.0";
    strictDeps = true;
    doCheck = false;
    nativeBuildInputs = [
      pkgs.cargo-zigbuild
      pkgs.zig
    ];
    preBuild = zigSetup;
  };

  # The dependencies of `cargo zigbuild --release --target <target> <args>`.
  deps =
    target: args:
    craneLib.buildDepsOnly (
      common
      // {
        pname = "pinna-deps-${target}";
        cargoCheckCommand = ":";
        cargoBuildCommand = "cargoWithProfile zigbuild";
        cargoExtraArgs = "--locked --target ${target} ${args}";
      }
    );

  # `cargo zigbuild --release --target <target> <args>`, as the justfile runs
  # it, installing what install lists from target/<target>/release/.
  build =
    {
      name,
      target,
      args,
      cargoArtifacts,
      install,
    }:
    craneLib.mkCargoDerivation (
      common
      // {
        pname = name;
        inherit cargoArtifacts;
        PINNA_VERSION = version;
        preBuild = zigSetup + keySetup;
        buildPhaseCargoCommand = "cargoWithProfile zigbuild --locked --target ${target} ${args}";
        installPhaseCommand = ''
          cd target/${lib.head (lib.splitString "." target)}/release
          ${install}
        '';
      }
    );

  bins = ''
    find . -maxdepth 1 -type f -executable -exec install -Dm0755 -t $out/bin {} +
  '';

  arm = "armv7-unknown-linux-musleabihf";
  x86 = "x86_64-unknown-linux-musl";
  armDeps = deps arm "--workspace --bins";
  x86Deps = deps x86 "--workspace --bins";

  # The host's build for the checks, as `just check` runs them (debug).
  hostCommon = {
    src = testSrc;
    pname = "pinna";
    version = "0.1.0";
    strictDeps = true;
    CARGO_PROFILE = "dev";
  };
  hostDeps = craneLib.buildDepsOnly (hostCommon // { pname = "pinna-deps-host"; });
in
{
  packages = {
    # `just rust-arm`: the satellite's binaries.
    rust-arm = build {
      name = "pinna-rust-arm";
      target = arm;
      args = "--workspace --bins";
      cargoArtifacts = armDeps;
      install = bins;
    };
    # `just rust-x86`: the virtual Echo Dot's binaries, and the host tools
    # (pinna-image, pinna-bootimg) that build the images.
    rust-x86 = build {
      name = "pinna-rust-x86";
      target = x86;
      args = "--workspace --bins";
      cargoArtifacts = x86Deps;
      install = bins;
    };
    # pinna-init for the initramfs and pinna-bootctl for the Echo Dot (5th
    # gen)'s installer, each built on its own as the justfile builds them.
    pinna-init-arm = build {
      name = "pinna-init-arm";
      target = arm;
      args = "-p pinna-init";
      cargoArtifacts = armDeps;
      install = bins;
    };
    pinna-init-x86 = build {
      name = "pinna-init-x86";
      target = x86;
      args = "-p pinna-init";
      cargoArtifacts = x86Deps;
      install = bins;
    };
    pinna-bootctl-arm = build {
      name = "pinna-bootctl-arm";
      target = arm;
      args = "-p pinna-bootctl";
      cargoArtifacts = armDeps;
      install = bins;
    };
    # `just ladspa`: the glibc plugin for Debian's PipeWire, lib/<target>/.
    ladspa = pkgs.symlinkJoin {
      name = "pinna-ladspa";
      paths =
        map
          (
            target:
            build {
              name = "pinna-ladspa-${lib.head (lib.splitString "-" target)}";
              inherit target;
              args = "-p pinna-ladspa";
              cargoArtifacts = deps target "-p pinna-ladspa";
              install = ''
                install -Dm0644 libpinna_ladspa.so $out/lib/${lib.head (lib.splitString "." target)}/libpinna_ladspa.so
              '';
            }
          )
          [
            "armv7-unknown-linux-gnueabihf.2.36"
            "x86_64-unknown-linux-gnu.2.36"
          ];
    };
  };

  # `just check`.
  checks = {
    fmt = craneLib.cargoFmt {
      inherit src;
      pname = "pinna";
      version = "0.1.0";
      cargoExtraArgs = "--all";
    };
    clippy = craneLib.cargoClippy (
      hostCommon
      // {
        cargoArtifacts = hostDeps;
        cargoClippyExtraArgs = "--workspace --all-targets -- -D warnings";
      }
    );
    test = craneLib.cargoTest (
      hostCommon
      // {
        cargoArtifacts = hostDeps;
        cargoTestExtraArgs = "--workspace";
        # pinna-image's tests check its dm-verity tree against veritysetup.
        nativeBuildInputs = [ pkgs.cryptsetup ];
        # reqwest's clients load the system's certificates, even for http://.
        SSL_CERT_FILE = "${pkgs.cacert}/etc/ssl/certs/ca-bundle.crt";
        preCheck = "export HOME=$TMPDIR";
      }
    );
  };
}
