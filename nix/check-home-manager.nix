# Evaluates the Home Manager module without Home Manager: the options it sets
# are stand-ins. `just home-manager-module` runs it.
let
  flake = builtins.getFlake "git+file://${toString ../.}?shallow=1";
  inherit (flake.inputs.nixpkgs) lib;
  # The flake packages Proofread for Linux alone, so a Mac checks the module
  # as a Linux host of its own architecture has it. Nothing is built.
  system = builtins.replaceStrings [ "darwin" ] [ "linux" ] builtins.currentSystem;
  pkgs = flake.inputs.nixpkgs.legacyPackages.${system};
in
(import ./checks.nix {
  self = flake;
  inherit lib pkgs;
}).homeManager
