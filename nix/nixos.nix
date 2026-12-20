# The NixOS module. Installs Proofread system-wide. For declarative settings
# and plugins, use the Home Manager module (homeModules.default).
{ self }:
{
  config,
  lib,
  pkgs,
  ...
}:
let
  inherit (lib)
    mkEnableOption
    mkIf
    mkOption
    types
    ;
  cfg = config.programs.proofread;
in
{
  options.programs.proofread = {
    enable = mkEnableOption "Proofread";

    package = mkOption {
      type = types.package;
      default = self.packages.${pkgs.stdenv.hostPlatform.system}.default;
      defaultText = lib.literalMD "the package of Proofread's flake";
      description = "The Proofread package to install.";
    };
  };

  config = mkIf cfg.enable {
    environment.systemPackages = [ cfg.package ];
  };
}
