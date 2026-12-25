{
  description = "Tyller - open-source lightweight cross-platform AI-native terminal (ADE)";

  inputs.nixpkgs.url = "github:nixos/nixpkgs/nixos-unstable";

  outputs = { self, nixpkgs }: let
    sources = builtins.fromJSON (builtins.readFile ./nix/sources.json);
    forAllSystems = nixpkgs.lib.genAttrs (builtins.attrNames sources.hashes);
  in {
    packages = forAllSystems (system: let
      pkgs = nixpkgs.legacyPackages.${system};
    in {
      tyller = pkgs.callPackage ./nix/package.nix { };
      default = self.packages.${system}.tyller;
    });

    nixosModules.tyller = { pkgs, ... }: {
      environment.systemPackages = [ self.packages.${pkgs.system}.tyller ];
    };

    darwinModules.tyller = { pkgs, ... }: {
      environment.systemPackages = [ self.packages.${pkgs.system}.tyller ];
    };
  };
}
