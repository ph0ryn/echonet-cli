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
    in
    {
      packages = forAllSystems (
        system:
        let
          pkgs = import nixpkgs { inherit system; };
          enl = pkgs.buildGoModule {
            pname = "enl";
            version = "0.1.0";
            src = ./.;
            subPackages = [ "cmd/enl" ];
            # Replace with the hash reported by `nix build` after updating go.mod/go.sum.
            vendorHash = pkgs.lib.fakeHash;
            env.CGO_ENABLED = 0;
            ldflags = [
              "-s"
              "-w"
            ];
          };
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
