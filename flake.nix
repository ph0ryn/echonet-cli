{
  description = "enl — stateless one-shot CLI for ECHONET Lite devices";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
  };

  outputs =
    { self, nixpkgs }:
    let
      systems = [
        "x86_64-linux"
        "aarch64-linux"
        "aarch64-darwin"
      ];
      forAllSystems = nixpkgs.lib.genAttrs systems;
      mkEnl =
        pkgs:
        pkgs.buildGoModule {
          pname = "enl";
          version = "0.1.1";
          src = ./.;
          subPackages = [ "cmd/enl" ];
          vendorHash = "sha256-u4UXgh88G56H167Qs/aujN99nOCHF6nn3hV31Dp8BKY=";
          env.CGO_ENABLED = 0;
          ldflags = [
            "-s"
            "-w"
          ];
          meta.mainProgram = "enl";
        };
    in
    {
      overlays.default = final: _prev: {
        enl = mkEnl final;
      };

      packages = forAllSystems (
        system:
        let
          pkgs = import nixpkgs { inherit system; };
          enl = mkEnl pkgs;
        in
        {
          inherit enl;
          default = enl;
        }
      );

      checks = forAllSystems (
        system:
        let
          pkgs = import nixpkgs { inherit system; };
        in
        {
          fmt = pkgs.runCommand "enl-gofmt" { nativeBuildInputs = [ pkgs.go ]; } ''
            cd ${./.}
            unformatted=$(gofmt -l .)
            if [ -n "$unformatted" ]; then
              echo "Unformatted files:"
              echo "$unformatted"
              exit 1
            fi
            touch $out
          '';
          build-and-test = self.packages.${system}.enl;
        }
      );

      devShells = forAllSystems (
        system:
        let
          pkgs = import nixpkgs { inherit system; };
        in
        {
          default = pkgs.mkShell {
            packages = [
              pkgs.go
              pkgs.jq
              pkgs.govulncheck
            ];
          };
        }
      );
    };
}
