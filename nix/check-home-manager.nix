# Evaluates the module without Home Manager: the options it sets are stand-ins.
# `just home-manager-module` runs it.
let
  flake = builtins.getFlake "git+file://${toString ../.}?shallow=1";
  inherit (flake.inputs.nixpkgs) lib;
  pkgs = flake.inputs.nixpkgs.legacyPackages.${builtins.currentSystem};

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
        xdg.configFile = files;
        xdg.dataFile = files;
      };
  };

  evaluate =
    settings:
    (lib.evalModules {
      modules = [
        flake.homeModules.default
        standIns
        {
          programs.proofread = {
            enable = true;
          }
          // settings;
        }
      ];
      specialArgs = { inherit pkgs; };
    }).config;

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
      check_pull_requests = false;
      finish_on = "handoff";
      handoff_format = "markdown";
      handoff_folder = "~/handoffs";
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
  withSecret = evaluate {
    plugins.${id} = {
      source = plugin;
      settings.api_key = "made-up key";
    };
  };
  failed = lib.filter (it: !it.assertion) withSecret.assertions;

  checks = {
    "the committed managed.json is what the module writes: ${builtins.toJSON written}" =
      written == committed;
    "the package is this flake's" = lib.all (it: it.pname == "proofread") everything.home.packages;
    "a plugin that is off is linked too" =
      everything.xdg.dataFile == {
        "proofread/plugins/${id}".source = "${plugin}";
      };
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
        };
      }).later == {
        some = [
          1
          "two"
        ];
      };
    "only what is set is written" =
      managed { settings.wrap_lines = false; } == {
        version = 1;
        managed_by = "Home Manager";
        wrap_lines = false;
      };
    "a value that Proofread does not take is refused" = isRefused { settings.theme = "blue"; };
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
      lib.length failed == 1 && !lib.hasInfix "made-up" (lib.head failed).message;
  };
  wrong = lib.attrNames (lib.filterAttrs (_: isRight: !isRight) checks);
in
if wrong == [ ] then
  "The Home Manager module passes ${toString (lib.length (lib.attrNames checks))} checks."
else
  throw "The Home Manager module fails:\n${lib.concatLines wrong}"
