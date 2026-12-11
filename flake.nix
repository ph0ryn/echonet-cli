{
  description = "enl — stateless one-shot CLI for ECHONET Lite devices";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
    crane.url = "github:ipetkov/crane";
    rust-overlay = {
      url = "github:oxalica/rust-overlay";
      inputs.nixpkgs.follows = "nixpkgs";
    };
  };

  outputs =
    {
      self,
      nixpkgs,
      crane,
      rust-overlay,
    }:
    let
      # x86_64-darwin was dropped in nixpkgs 26.11.
      systems = [
        "x86_64-linux"
        "aarch64-linux"
        "aarch64-darwin"
      ];

      # File::try_lock() needs Rust >= 1.89; rust-overlay requires a full patch version.
      rustVersion = "1.89.0";

      forAllSystems = nixpkgs.lib.genAttrs systems;

      perSystem = forAllSystems (
        system:
        let
          pkgs = import nixpkgs {
            inherit system;
            overlays = [ (import rust-overlay) ];
          };

          mkToolchain =
            p:
            p.rust-bin.stable."${rustVersion}".default.override {
              extensions = [
                "rustfmt"
                "clippy"
              ];
              targets = [
                "x86_64-unknown-linux-musl"
                "aarch64-unknown-linux-musl"
              ];
            };

          craneLib = (crane.mkLib pkgs).overrideToolchain mkToolchain;

          src = craneLib.cleanCargoSource ./.;

          commonArgs = {
            inherit src;
            cargoLock = ./Cargo.lock;
            pname = "echonet-cli";
            version = "0.1.0";
            strictDeps = true;
          };

          cargoArtifacts = craneLib.buildDepsOnly commonArgs;

          enl = craneLib.buildPackage (
            commonArgs
            // {
              inherit cargoArtifacts;
              pname = "enl";
            }
          );

          # Defined on all systems so darwin eval passes; only built on Linux (see checks.musl).
          muslTarget =
            if pkgs.stdenv.hostPlatform.isAarch64 then
              "aarch64-unknown-linux-musl"
            else
              "x86_64-unknown-linux-musl";

          enlMusl = craneLib.buildPackage (
            commonArgs
            // {
              pname = "enl-musl";
              CARGO_BUILD_TARGET = muslTarget;
              CARGO_BUILD_RUSTFLAGS = "-C target-feature=+crt-static";
              doCheck = false; # tests run natively in checks.test
            }
          );
        in
        {
          packages = {
            inherit enl;
            enl-musl = enlMusl;
            default = enl;
          };

          checks = {
            fmt = craneLib.cargoFmt { inherit src; };

            clippy = craneLib.cargoClippy (
              commonArgs
              // {
                inherit cargoArtifacts;
                cargoClippyExtraArgs = "--all-targets -- -D warnings";
              }
            );

            test = craneLib.cargoTest (
              commonArgs
              // {
                inherit cargoArtifacts;
              }
            );
          }
          // pkgs.lib.optionalAttrs pkgs.stdenv.hostPlatform.isLinux {
            musl = enlMusl;
          };

          devShells.default = pkgs.mkShell {
            packages = [
              (mkToolchain pkgs)
              pkgs.jq
              pkgs.cargo-audit # run manually: fetches the advisory DB over the network
            ];
          };
        }
      );
    in
    {
      packages = forAllSystems (system: perSystem.${system}.packages);
      checks = forAllSystems (system: perSystem.${system}.checks);
      devShells = forAllSystems (system: perSystem.${system}.devShells);
    };
}
