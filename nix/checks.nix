# Pure evaluation checks for the NixOS and Home Manager modules, shared by
# `flake.nix` (`nix flake check`) and the standalone `nix/check-*.nix` entry
# points (`just check`).
{
  self,
  lib,
  pkgs,
}:
let
  homeManager =
    let
      standIns = {
        options =
          let
            files = lib.mkOption {
              type = lib.types.attrsOf (lib.types.attrsOf lib.types.anything);
              default = { };
            };
          in
          {
            assertions = lib.mkOption { type = lib.types.listOf lib.types.anything; };
            home.packages = lib.mkOption { type = lib.types.listOf lib.types.raw; };
            home.file = files;
            xdg.enable = lib.mkEnableOption "the XDG folders";
            xdg.configFile = files;
            xdg.dataFile = files;
          };
      };

      evaluateWith =
        pkgs: module: settings:
        (lib.evalModules {
          modules = [
            self.homeModules.default
            standIns
            module
            {
              programs.proofread = {
                enable = true;
              }
              // settings;
            }
          ];
          specialArgs = { inherit pkgs; };
        }).config;
      # The same checks on every system: the module asks only this of it.
      onDarwin =
        isDarwin:
        pkgs
        // {
          stdenv = pkgs.stdenv // {
            hostPlatform = pkgs.stdenv.hostPlatform // {
              inherit isDarwin;
            };
          };
        };
      evaluate = evaluateWith (onDarwin false) { };
      macPkgs = onDarwin true;
      onMac = evaluateWith macPkgs { } {
        settings.wrap_lines = false;
        plugins.${id}.source = plugin;
      };
      onMacWithXdg = evaluateWith macPkgs { xdg.enable = true; } { settings.wrap_lines = false; };

      file = config: config.xdg.configFile."proofread/managed.json".text;
      managed = settings: builtins.fromJSON (file (evaluate settings));
      # Whole, so that nothing in it is left unevaluated.
      isRefused = settings: !(builtins.tryEval (builtins.deepSeq (managed settings) true)).success;

      id = "dev.proofread.example.settings";
      plugin = ../fixtures/settings-plugin;

      # Every setting at another value than its default.
      everything = evaluate {
        settings = {
          theme = "dark";
          interface_size = 110;
          code_font = "Fira Code";
          code_size = 90;
          wrap_lines = false;
          coverage = "automatic";
          unchanged_lines = "whole_file";
          generated_files = [
            "api/client/"
            "*.snap"
            "!Cargo.lock"
          ];
          editor = "command";
          editor_command = "foot vim +{line} {file}";
          language_server_rust = "/nix/store/rust-analyzer/bin/rust-analyzer";
          language_server_typescript = "/nix/store/typescript/bin/tsc";
          language_server_python = "/nix/store/ty/bin/ty";
          language_server_go = "/nix/store/gopls/bin/gopls";
          check_pull_requests = false;
          finish_on = "handoff";
          handoff_format = "markdown";
          handoff_folder = "~/handoffs";
          notify_review_requests = true;
          notify_pull_request = true;
          notify_branch = true;
          notify_runs = true;
        };
        plugins = {
          "dev.proofread.github".enable = true;
          ${id} = {
            source = plugin;
            enable = false;
            settings = {
              greeting = "Hello";
              tone = "warm";
              rows = 2;
              wait = 30;
              signed = true;
              folder = "~/templates";
            };
            secretFiles.api_key = "\${XDG_RUNTIME_DIR}/agenix/example";
          };
        };
      };
      committed = lib.importJSON ../crates/proofread-preferences/src/tests/managed.json;
      written = builtins.fromJSON (
        # Where the fixture is in the store changes with it.
        builtins.replaceStrings [ "${plugin}" ] [ "/nix/store/settings-plugin" ] (
          builtins.unsafeDiscardStringContext (file everything)
        )
      );

      nothing = evaluate { };
      secretFile = path: {
        plugins.${id}.secretFiles.api_key = path;
      };
      failed = settings: lib.filter (it: !it.assertion) (evaluate settings).assertions;
      withSecret =
        source:
        failed {
          plugins.${id} = {
            inherit source;
            settings.api_key = "made-up key";
          };
        };
      # As a flake input is: in the store already, and an attribute set.
      input = {
        outPath = "${self}/fixtures/settings-plugin";
      };
      # It cannot be built, so the check fails if anything tries to.
      package = derivation {
        name = "never-built";
        system = "none";
        builder = "none";
      };

      checks = {
        "the committed managed.json is what the module writes: ${builtins.toJSON written}" =
          written == committed;
        "the package is this flake's" = lib.all (it: it.pname == "proofread") everything.home.packages;
        "a plugin that is off is linked too" =
          everything.xdg.dataFile == {
            "proofread/plugins/${id}".source = "${plugin}";
          };
        "on macOS the files are in Application Support, where Proofread looks" =
          lib.attrNames onMac.home.file == [
            "Library/Application Support/proofread/config/managed.json"
            "Library/Application Support/proofread/data/plugins/${id}"
          ]
          && onMac.xdg.configFile == { }
          && onMac.xdg.dataFile == { };
        "on macOS with the XDG folders set, the files are in them" =
          lib.attrNames onMacWithXdg.xdg.configFile == [ "proofread/managed.json" ]
          && onMacWithXdg.home.file == { };
        "nothing set writes nothing" = nothing.xdg.configFile == { } && nothing.xdg.dataFile == { };
        "a plugin with nothing set writes nothing" =
          (evaluate { plugins.${id} = { }; }).xdg.configFile == { };
        "an unknown key passes through" =
          (managed {
            settings.later = {
              some = [
                1
                "two"
              ];
              none = { };
            };
          }).later == {
            some = [
              1
              "two"
            ];
            none = { };
          };
        "only what is set is written" =
          managed { settings.wrap_lines = false; } == {
            version = 1;
            managed_by = "Home Manager";
            wrap_lines = false;
          };
        "a value that Proofread does not take is refused" =
          lib.all (settings: isRefused { inherit settings; })
            [
              { theme = "blue"; }
              { generated_files = "dist/"; }
              { language_server_go = "gopls"; }
            ];
        "a secret's path is taken as agenix and sops-nix give it" =
          lib.all (path: !isRefused (secretFile path))
            [
              "/run/agenix/example"
              "%r/secrets/example"
              "~/.config/sops-nix/secrets/example"
            ];
        "a secret in the Nix store, or no path, is refused" = lib.all (path: isRefused (secretFile path)) [
          ../README.md
          "${builtins.storeDir}/example"
          "made-up key"
        ];
        "a Nix path is refused as a setting" = isRefused {
          plugins.${id}.settings.folder = ../fixtures;
        };
        "a folder given as text is refused" = isRefused {
          plugins.${id}.source = "/srv/plugin";
        };
        "a secret's value is told of, and not repeated" =
          lib.all
            (
              source:
              let
                told = withSecret source;
              in
              lib.length told == 1 && !lib.hasInfix "made-up" (lib.head told).message
            )
            [
              plugin
              input
              "${input}"
              "${self}/fixtures/settings-plugin"
            ];
        "a package is not built to look for its secrets" = withSecret package == [ ];
        "nothing is told of where nothing is wrong" =
          failed { } == [ ] && lib.all (it: it.assertion) everything.assertions;
        "a key that the module writes itself is refused" =
          lib.all
            (
              settings:
              lib.length (failed {
                inherit settings;
              }) == 1
            )
            [
              { plugins.${id}.on = false; }
              { version = 2; }
              { managed_by = "Me"; }
            ];
      };
      wrong = lib.attrNames (lib.filterAttrs (_: isRight: !isRight) checks);
    in
    if wrong == [ ] then
      "The Home Manager module passes ${toString (lib.length (lib.attrNames checks))} checks."
    else
      throw "The Home Manager module fails:\n${lib.concatLines wrong}";

  nixos =
    let
      standIns = {
        options.environment.systemPackages = lib.mkOption {
          type = lib.types.listOf lib.types.raw;
          default = [ ];
        };
      };

      evaluate =
        module:
        (lib.evalModules {
          modules = [
            self.nixosModules.default
            standIns
            module
          ];
          specialArgs = { inherit pkgs; };
        }).config;

      disabled = evaluate { };
      enabled = evaluate { programs.proofread.enable = true; };
      customPackage = derivation {
        name = "custom-proofread";
        system = pkgs.stdenv.hostPlatform.system;
        builder = "none";
      };
      overridden = evaluate {
        programs.proofread = {
          enable = true;
          package = customPackage;
        };
      };

      overlaid = pkgs.extend self.overlays.default;

      checks = {
        "disabled installs nothing" = disabled.environment.systemPackages == [ ];
        "enabled installs this flake's proofread package" =
          lib.length enabled.environment.systemPackages == 1
          && (lib.head enabled.environment.systemPackages).pname == "proofread";
        "package option overrides the default" = overridden.environment.systemPackages == [ customPackage ];
        "overlay exposes proofread without infinite recursion" = overlaid.proofread.pname == "proofread";
      };
      wrong = lib.attrNames (lib.filterAttrs (_: isRight: !isRight) checks);
    in
    if wrong == [ ] then
      "The NixOS module passes ${toString (lib.length (lib.attrNames checks))} checks."
    else
      throw "The NixOS module fails:\n${lib.concatLines wrong}";
in
{
  inherit homeManager nixos;
}
