# The files the fetch scripts download, as fixed-output derivations (ADR 0040).
# Each runs the script that `just` runs, so the list of files and their
# sha256 stays in the script. The name carries the script's hash: a changed
# list can't reuse an old download, and the build fails until the hash below
# is updated.
{ pkgs }:
let
  inherit (pkgs) lib;

  fetched =
    {
      name,
      scripts,
      hash,
      nativeBuildInputs ? [ ],
      run,
    }:
    pkgs.stdenvNoCC.mkDerivation {
      name = "${name}-${
        builtins.substring 0 12 (
          builtins.hashString "sha256" (lib.concatMapStrings (s: builtins.readFile s) scripts)
        )
      }";
      outputHashMode = "recursive";
      outputHashAlgo = "sha256";
      outputHash = hash;
      nativeBuildInputs = [
        pkgs.curl
        pkgs.cacert
      ]
      ++ nativeBuildInputs;
      dontUnpack = true;
      # The scripts find the checkout from their own path: give them one.
      buildPhase = ''
        mkdir -p work/scripts
        ${lib.concatMapStrings (s: "cp ${s} work/scripts/${baseNameOf s}\n") scripts}
        ${run}
      '';
      dontInstall = true;
      dontFixup = true;
    };
in
{
  # Amazon's Wi-Fi/BT firmware and FPGA bitstream, linux-firmware's MT7668
  # and MT7663 files: blobs/firmware/.
  firmware = fetched {
    name = "pinna-firmware";
    scripts = [ ../scripts/fetch-firmware.sh ];
    hash = "sha256-EtljWu1ulFP28ZxRTAQFkzZmrHLSRQpi+K3WX6SJyfo=";
    run = "bash work/scripts/fetch-firmware.sh $out";
  };

  # The wake word models and the float16 speaker model: blobs/models/.
  models = fetched {
    name = "pinna-models";
    scripts = [
      ../scripts/fetch-models.sh
      ../scripts/speaker-f16.py
    ];
    hash = "sha256-2v8OYpCDLWr6ST3bcilCDAs7Ra7lunyST8QTpnDZ5H8=";
    nativeBuildInputs = [
      pkgs.uv
      pkgs.python312
    ];
    run = ''
      export HOME=$TMPDIR UV_CACHE_DIR=$TMPDIR/uv UV_PYTHON_DOWNLOADS=never UV_PYTHON_PREFERENCE=only-system
      # numpy's and onnx's wheels link against libstdc++ and zlib.
      export LD_LIBRARY_PATH=${
        lib.makeLibraryPath [
          pkgs.stdenv.cc.cc.lib
          pkgs.zlib
        ]
      }
      bash work/scripts/fetch-models.sh
      cp -r work/blobs/models $out
    '';
  };

  # Debian's static busybox for the initramfs: busybox-armhf, busybox-amd64.
  busybox = fetched {
    name = "pinna-busybox";
    scripts = [ ../scripts/fetch-busybox.sh ];
    hash = "sha256-DoOqDqoJKVHFO5NqzAh7u89WMbHuXuyYC/lGzdUx9Fk=";
    nativeBuildInputs = [ pkgs.dpkg ];
    run = ''
      bash work/scripts/fetch-busybox.sh armhf
      bash work/scripts/fetch-busybox.sh amd64
      mkdir -p $out
      cp work/build/busybox/busybox-armhf work/build/busybox/busybox-amd64 $out/
    '';
  };
}
