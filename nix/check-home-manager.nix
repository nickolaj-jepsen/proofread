# Evaluates the Home Manager module without Home Manager: the options it sets
# are stand-ins. `just home-manager-module` runs it.
let
  flake = builtins.getFlake "git+file://${toString ../.}?shallow=1";
  inherit (flake.inputs.nixpkgs) lib;
  pkgs = flake.inputs.nixpkgs.legacyPackages.${builtins.currentSystem};
in
(import ./checks.nix {
  self = flake;
  inherit lib pkgs;
}).homeManager
