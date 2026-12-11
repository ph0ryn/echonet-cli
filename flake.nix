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
      # nixpkgs 26.11 (unstable) で x86_64-darwin は廃止されたため対象外。
      systems = [
        "x86_64-linux"
        "aarch64-linux"
        "aarch64-darwin"
      ];

      # File::try_lock() が安定した Rust 1.89 系を下限として pin する。
      # rust-overlay のバージョンキーは完全な patch 版が必要で、"1.89" は
      # 存在せず "1.89.0" が存在する（nix eval で確認済み。latest への
      # フォールバックは不要だった）。
      rustVersion = "1.89.0";

      forAllSystems = nixpkgs.lib.genAttrs systems;

      # flake 出力は packages.<system> / checks.<system> / devShells.<system>
      # の形が必須のため、システム毎の出力を一度まとめて組み替える。
      perSystem = forAllSystems (
        system:
        let
          pkgs = import nixpkgs {
            inherit system;
            overlays = [ (import rust-overlay) ];
          };

          # musl ターゲットも同じ toolchain に含めることで、Linux 向け musl
          # ビルドでも darwin 上での評価でも toolchain が解決できる。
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

          # musl 用も同じ toolchain 上書きパターンを使う（crane の cross-musl 例）。
          # 違いは CARGO_BUILD_TARGET / RUSTFLAGS の指定のみ。
          craneLibMusl = (crane.mkLib pkgs).overrideToolchain mkToolchain;

          src = craneLib.cleanCargoSource ./.;

          # Cargo.lock を直接読む通常の crane パターン（cargoHash 管理なし）。
          # pname / version は Cargo.toml の package.name / version と合わせる
          # （crane が Cargo.toml から推論できなくても評価できるように明示する）。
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

          # Linux x86_64 / aarch64 向け musl 完全静的ビルド。
          # 他システム（darwin 等）でも attr は存在し評価が通るよう、ホストの
          # アーキテクチャに対応する musl ターゲットで常時定義する。
          # darwin 上ではビルドされない前提（Linux の CI / リリースで使う）。
          muslTarget =
            if pkgs.stdenv.hostPlatform.isAarch64 then
              "aarch64-unknown-linux-musl"
            else
              "x86_64-unknown-linux-musl";

          enlMusl = craneLibMusl.buildPackage (
            commonArgs
            // {
              pname = "enl-musl";
              CARGO_BUILD_TARGET = muslTarget;
              CARGO_BUILD_RUSTFLAGS = "-C target-feature=+crt-static";
              # musl ターゲット向けにテストは実行できないため無効化する
              # （テストは CI の nix-check / ネイティブ checks で担保する）。
              doCheck = false;
            }
          );
        in
        {
          packages = {
            inherit enl;
            enl-musl = enlMusl;
            default = enl;
          };

          # 品質ゲート: docs/verification.md の fmt / clippy / test を集約する。
          # Linux では musl ビルドも checks に含め、CI の `nix flake check` で
          # 実際にビルドされるようにする（verification.md の musl 担保）。
          # darwin では含めない（fmt/clippy/test のみ。eval は通る）。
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
              # cargo-audit は advisory-db の外部取得を伴うため devShell から
              # 手動実行する（nix flake check には含めない）。
              pkgs.cargo-audit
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
