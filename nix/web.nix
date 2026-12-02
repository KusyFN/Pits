# The dashboard (ADR 0005) and the checks `just web-check` and
# `just updates-test` run (ADR 0040).
{ pkgs }:
let
  inherit (pkgs) lib;

  sourceWith =
    files:
    lib.fileset.toSource {
      root = ../.;
      fileset = lib.fileset.unions files;
    };

  # node_modules from dashboard/package-lock.json. importNpmLock fetches each
  # package by the hash the lock file records, so a dependency update (by hand
  # or by Renovate) needs no hash here.
  npm = {
    nodejs = pkgs.nodejs_24;
    npmDeps = pkgs.importNpmLock {
      package = lib.importJSON ../dashboard/package.json;
      packageLock = lib.importJSON ../dashboard/package-lock.json;
    };
    npmConfigHook = pkgs.importNpmLock.npmConfigHook;
  };
in
{
  # `just web`: dashboard/dist, which pinnad serves.
  dashboard = pkgs.buildNpmPackage (
    npm
    // {
      pname = "pinna-dashboard";
      version = "0";
      src = sourceWith [
        ../dashboard
        ../design
      ];
      sourceRoot = "source/dashboard";
      installPhase = "cp -r dist $out";
      dontFixup = true;
    }
  );

  # `just web-check`: design tokens, generated API code, unit tests,
  # svelte-check. The staleness check diffs against git, so the tree is
  # committed first.
  web-check = pkgs.buildNpmPackage (
    npm
    // {
      pname = "pinna-web-check";
      version = "0";
      src = sourceWith [
        ../dashboard
        ../design
        ../proto
        ../website/src/content/docs/api-reference.md
      ];
      sourceRoot = "source/dashboard";
      nativeBuildInputs = [ pkgs.git ];
      buildPhase = ''
        runHook preBuild
        (
          cd ..
          chmod -R u+w .
          git init -q
          git add -A
          git -c user.name=nix -c user.email=nix@localhost commit -qm tree
        )
        npm run check
        runHook postBuild
      '';
      installPhase = "touch $out";
    }
  );

  # `just updates-test`: the release service's tests.
  updates-test = pkgs.runCommand "pinna-updates-test" { nativeBuildInputs = [ pkgs.nodejs_24 ]; } ''
    cp -r ${sourceWith [ ../services/updates ]}/services/updates updates
    cd updates
    node --test 'test/*.test.ts'
    touch $out
  '';
}
