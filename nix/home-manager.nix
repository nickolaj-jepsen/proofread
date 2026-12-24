# The Home Manager module. It writes what is set here to managed.json, which
# Proofread reads and never changes.
{ self }:
{
  config,
  lib,
  pkgs,
  ...
}:
let
  inherit (lib) mkOption types;
  cfg = config.programs.proofread;

  # A JSON value. A Nix path is none: it would be copied to the Nix store, and a
  # secret with it.
  value =
    with types;
    nullOr (oneOf [
      bool
      int
      float
      str
      (listOf value)
      (attrsOf value)
    ])
    // {
      description = "JSON value (a path is written as text)";
    };

  secretPath = types.mkOptionType {
    name = "secretPath";
    description = ''
      path of a decrypted file, given as text, such as "/run/agenix/name" or
      config.age.secrets.name.path. A Nix path, or anything else in the Nix
      store, is refused, because every user of the computer can read it there'';
    descriptionClass = "noun";
    check =
      path:
      lib.isString path
      && !lib.hasPrefix builtins.storeDir path
      && lib.any (start: lib.hasPrefix start path) [
        "/"
        "~/"
        "%r/"
        "\${XDG_RUNTIME_DIR}/"
      ];
    merge = lib.options.mergeEqualOption;
  };

  # Text would leave the folder where Home Manager copies it from, and Proofread
  # would not find the same one.
  source = types.addCheck types.path (path: !lib.isString path || builtins.hasContext path) // {
    description = "path or package (a path is written without quotes)";
  };

  # A package is none: it is a folder, and the program is a file in it.
  program = types.strMatching "/.+" // {
    description = "full path of a program, such as \"\${pkgs.gopls}/bin/gopls\"";
  };

  setting =
    type: description:
    mkOption {
      type = types.nullOr type;
      default = null;
      inherit description;
    };

  plugin = types.submodule {
    options = {
      source = setting source "The folder of the plugin. It counts as approved. Null for one that comes with Proofread.";
      enable = setting types.bool "Whether it runs. Null leaves it to its switch in Proofread.";
      settings = mkOption {
        type = types.attrsOf value;
        default = { };
        description = "The settings on its page, by the keys in its proofread-plugin.json. Never a secret.";
      };
      secretFiles = mkOption {
        type = types.attrsOf secretPath;
        default = { };
        example = lib.literalExpression "{ api_key = config.age.secrets.example.path; }";
        description = "The paths of the files its secrets are in, by the keys of their settings.";
      };
    };
  };

  isSet = lib.filterAttrs (_: value: value != null);
  notEmpty = lib.filterAttrs (_: value: value != null && value != { });

  plugins = lib.mapAttrs (
    _: plugin:
    notEmpty {
      folder = if plugin.source == null then null else "${plugin.source}";
      on = plugin.enable;
      settings = isSet plugin.settings;
      secret_files = plugin.secretFiles;
    }
  ) cfg.plugins;

  managed = isSet cfg.settings // notEmpty { plugins = notEmpty plugins; };

  # Proofread reads the XDG folders where Home Manager sets their variables, and
  # on macOS ~/Library/Application Support otherwise.
  appleFolders = pkgs.stdenv.hostPlatform.isDarwin && !config.xdg.enable;
  under = folder: lib.mapAttrs' (name: lib.nameValuePair "${folder}/${name}");

  configFiles = lib.optionalAttrs (managed != { }) {
    "managed.json".text = builtins.toJSON (
      managed
      // {
        version = 1;
        managed_by = "Home Manager";
      }
    );
  };

  # Also one that is off, or there would be nothing to turn on.
  dataFiles = lib.mapAttrs' (
    id: plugin: lib.nameValuePair "plugins/${id}" { source = plugin.folder; }
  ) (lib.filterAttrs (_: plugin: plugin ? folder) plugins);

  # What the module writes itself, and where each is set instead.
  ownKeys = {
    plugins = "Use programs.proofread.plugins.";
    managed_by = "The module writes it.";
    version = "The module writes it.";
  };

  # Whether the folder can be read without building anything: a path or a flake
  # input, and not a package.
  isReadable =
    folder: lib.all (from: from == { path = true; }) (lib.attrValues (builtins.getContext folder));

  # The keys of a plugin's secrets, as far as they can be known here.
  secretsOf =
    plugin:
    let
      # Keep a Nix path as a path so reading its manifest does not require a
      # separate store copy before evaluation (e.g. under `nix flake check --no-build`).
      file =
        if builtins.isPath plugin.source then
          plugin.source + "/proofread-plugin.json"
        else
          "${plugin.source}/proofread-plugin.json";
      readable = builtins.isPath plugin.source || isReadable "${plugin.source}";
      declared = lib.importJSON file;
    in
    lib.optionals (plugin.source != null && readable && lib.pathExists file) (
      map (setting: setting.key) (
        lib.filter (setting: setting.type or null == "secret") (declared.settings or [ ])
      )
    );
in
{
  options.programs.proofread = {
    enable = lib.mkEnableOption "Proofread";

    package = mkOption {
      type = types.package;
      default = self.packages.${pkgs.stdenv.hostPlatform.system}.default;
      defaultText = lib.literalMD "the package of Proofread's flake";
      description = "The Proofread package to install.";
    };

    settings = mkOption {
      default = { };
      description = "The settings to manage. Null, as each is at first, leaves one to Proofread.";
      type = types.submodule {
        freeformType = types.attrsOf value;
        options = {
          theme = setting (types.enum [
            "system"
            "light"
            "dark"
          ]) "The theme. System follows the desktop.";
          interface_size = setting (types.ints.between 80 200) "The size of the interface, in percent.";
          code_font = setting types.str "The font of code.";
          code_size = setting (types.ints.between 80 150) "The size of code, in percent of the interface's.";
          wrap_lines = setting types.bool "Whether long lines are wrapped.";
          coverage = setting (types.enum [
            "manual"
            "automatic"
            "off"
          ]) "How files are marked Reviewed: by hand, also when read, or not at all.";
          unchanged_lines = setting (types.enum [
            3
            10
            25
            "whole_file"
          ]) "The unchanged lines shown around a change.";
          generated_files = setting (types.listOf types.str) "Patterns of files that start collapsed, besides the well-known names. One that starts with ! keeps its files open.";
          editor = setting (types.enum [
            "vscode"
            "vscodium"
            "zed"
            "idea"
            "command"
          ]) "The editor files are opened in. With command it is what editor_command says.";
          editor_command = setting (types.strMatching ".*[{]file[}].*") "The program and its arguments. {file} and {line} are filled in, and no shell reads it.";
          language_server_rust = setting program "The path of the program that finds names in Rust code. Without one Proofread looks for rust-analyzer.";
          language_server_typescript = setting program "The path of the program that finds names in TypeScript and JavaScript code. Without one Proofread looks for tsc 7, tsgo, vtsls or typescript-language-server.";
          language_server_python = setting program "The path of the program that finds names in Python code. Without one Proofread looks for ty or zuban.";
          language_server_go = setting program "The path of the program that finds names in Go code. Without one Proofread looks for gopls.";
          check_pull_requests = setting types.bool "Whether an open pull request is checked for new commits.";
          finish_on = setting (types.enum [
            "github"
            "handoff"
          ]) "Where Finish review starts.";
          handoff_format = setting types.str "The id of the format of an agent handoff.";
          handoff_folder = setting types.str "The folder handoffs are saved to. A leading ~ is the home folder.";
          notify_review_requests = setting types.bool "Whether a notification tells that someone asks for your review in the open repository.";
          notify_pull_request = setting types.bool "Whether a notification tells of new commits on the pull request under review. It needs check_pull_requests.";
          notify_branch = setting types.bool "Whether a notification tells of new commits on the branch under review.";
          notify_runs = setting types.bool "Whether a notification tells that a plugin run has finished.";
        };
      };
    };

    plugins = mkOption {
      type = types.attrsOf plugin;
      default = { };
      description = "The plugins to install, turn on or off and set, by their ids.";
    };
  };

  config = lib.mkIf cfg.enable {
    assertions =
      lib.mapAttrsToList (key: instead: {
        assertion = !cfg.settings ? ${key};
        message = "programs.proofread.settings.${key} would be ignored. ${instead}";
      }) ownKeys
      ++ lib.concatLists (
        lib.mapAttrsToList (
          id: plugin:
          map (key: {
            assertion = !plugin.settings ? ${key};
            message =
              "programs.proofread.plugins.\"${id}\".settings.${key} is a secret, and this would put it in "
              + "the Nix store. Give the path of its file in secretFiles.${key}.";
          }) (secretsOf plugin)
        ) cfg.plugins
      );

    home.packages = [ cfg.package ];

    xdg.configFile = lib.mkIf (!appleFolders) (under "proofread" configFiles);
    xdg.dataFile = lib.mkIf (!appleFolders) (under "proofread" dataFiles);
    home.file = lib.mkIf appleFolders (
      under "Library/Application Support/proofread/config" configFiles
      // under "Library/Application Support/proofread/data" dataFiles
    );
  };
}
