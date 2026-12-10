{
  description = "Proofread — a native GPUI Kit review application";

  inputs.crane.url = "github:ipetkov/crane";
  inputs.nixpkgs.url = "github:NixOS/nixpkgs/0dc498bfe49baeb18b0f9891e800b53bb2603193";
  # Rust 1.100, which the pinned nixpkgs does not have yet. Return to nixpkgs'
  # rustc once it does.
  inputs.rust-overlay.url = "github:oxalica/rust-overlay/0e754f122e4ba67a11066ca5e6c469e421a083cc";
  inputs.rust-overlay.inputs.nixpkgs.follows = "nixpkgs";

  outputs =
    {
      crane,
      nixpkgs,
      rust-overlay,
      ...
    }:
    let
      systems = [
        "x86_64-linux"
        "aarch64-linux"
      ];
      eachSystem = f: nixpkgs.lib.genAttrs systems (system: f nixpkgs.legacyPackages.${system});

      # One Rust toolchain for the shell and the package.
      rustToolchain =
        pkgs:
        (rust-overlay.lib.mkRustBin { } pkgs).stable."1.100.1".minimal.override {
          extensions = [
            "clippy"
            "rustfmt"
          ];
        };

      # Libraries the GPUI Linux backend links against or loads at runtime,
      # plus the libgit2 the local Git adapter links through libgit2-sys.
      # The faces the theme names (Inter for the interface, JetBrains Mono for
      # code) and DejaVu as the fallback for hosts without a usable UI face.
      proofreadFonts =
        pkgs:
        pkgs.symlinkJoin {
          name = "proofread-fonts";
          paths = with pkgs; [
            dejavu_fonts
            inter
            jetbrains-mono
          ];
        };

      nativeLibraries =
        pkgs: with pkgs; [
          fontconfig
          freetype
          libgit2
          libx11
          libxcb
          libxcursor
          libxi
          libxkbcommon
          libxrandr
          vulkan-loader
          wayland
        ];

      # The workspace's sources and their vendored crates.
      workspaceSource = pkgs: {
        version = "0.1.0";
        src = pkgs.lib.fileset.toSource {
          root = ./.;
          fileset = pkgs.lib.fileset.unions [
            ./Cargo.toml
            ./Cargo.lock
            ./crates
            ./docs/plugins
            ./fixtures
            ./plugins
          ];
        };
        # Keep the existing nixpkgs vendor cache as well as Crane's compiled cache.
        cargoVendorDir =
          let
            # The vendoring runs the pinned toolchain's cargo: nixpkgs' older one
            # refuses gpui-kit's manifests ("`default-features = false` cannot
            # override workspace's `default-features`").
            vendored =
              (pkgs.makeRustPlatform {
                cargo = rustToolchain pkgs;
                rustc = rustToolchain pkgs;
              }).importCargoLock
                {
                  lockFile = ./Cargo.lock;
                  outputHashes."gpui-base-0.13.0" = "sha256-ipNM6nzZuZyM7771rKH322iIAp8eD5JLA4t281jAGt8=";
                };
          in
          # Crane reads the source replacement from the folder's `config.toml`;
          # nixpkgs writes it, git sources included, to `.cargo/config.toml`
          # with a relative directory. Without it cargo fetches gpui-kit. The
          # crates sit one folder down, where Crane looks for the sources whose
          # paths it strips from the binaries.
          pkgs.runCommand "cargo-vendor-config" { } ''
            mkdir $out
            ln -s ${vendored} $out/crates
            sed "s|^directory = \"cargo-vendor-dir\"$|directory = \"$out/crates\"|" \
              ${vendored}/.cargo/config.toml > $out/config.toml
          '';
      };

      proofread =
        pkgs:
        let
          craneLib = (crane.mkLib pkgs).overrideToolchain rustToolchain;
          common = workspaceSource pkgs // {
            pname = "proofread";
            nativeBuildInputs = [ pkgs.pkg-config ];
            buildInputs = nativeLibraries pkgs ++ [ pkgs.wayland-protocols ];
          };
        in
        craneLib.buildPackage (
          common
          // {
            cargoArtifacts = craneLib.buildDepsOnly common;
            # Only the app: the workspace also has development binaries (the stand-in GitHub).
            cargoExtraArgs = "--locked -p proofread-app";
            nativeBuildInputs = common.nativeBuildInputs ++ [ pkgs.makeWrapper ];

            # Wayland and Vulkan are opened by soname at runtime. The bundled
            # fonts are the interface's faces (Inter, JetBrains Mono, which the
            # theme names) and a fallback for hosts without a usable UI face; the
            # host's system and user font configuration still applies.
            postInstall =
              let
                bundledFonts = proofreadFonts pkgs;
              in
              ''
                mkdir -p $out/etc/fonts

                # Fontconfig reads this file instead of the compiled default. It
                # keeps the host's system and per-user configuration when they
                # exist and adds the bundled faces, so the theme's faces are there
                # and a host with no UI font still renders text.
                cat > $out/etc/fonts/fonts.conf <<EOF
                <?xml version="1.0"?>
                <!DOCTYPE fontconfig SYSTEM "urn:fontconfig:fonts.dtd">
                <fontconfig>
                  <include ignore_missing="yes">/etc/fonts/fonts.conf</include>
                  <include ignore_missing="yes" prefix="xdg">fontconfig/fonts.conf</include>
                  <include ignore_missing="yes">$out/etc/fonts/proofread-fonts.conf</include>
                </fontconfig>
                EOF

                cat > $out/etc/fonts/proofread-fonts.conf <<EOF
                <?xml version="1.0"?>
                <!DOCTYPE fontconfig SYSTEM "urn:fontconfig:fonts.dtd">
                <fontconfig>
                  <dir>${bundledFonts}/share/fonts</dir>
                </fontconfig>
                EOF

                # The first-party plugins ship with the application. Proofread
                # loads every plugin in this directory at startup without an
                # approval prompt, so what is installed here is what the release
                # trusts.
                mkdir -p $out/share/proofread
                cp -r --no-preserve=mode ${./plugins} $out/share/proofread/plugins

                wrapProgram $out/bin/proofread \
                  --prefix LD_LIBRARY_PATH : ${pkgs.lib.makeLibraryPath (nativeLibraries pkgs)} \
                  --prefix XDG_DATA_DIRS : ${bundledFonts}/share \
                  --set-default PROOFREAD_BUNDLED_PLUGINS "$out/share/proofread/plugins" \
                  --set-default FONTCONFIG_FILE "$out/etc/fonts/fonts.conf"
              '';

            meta = {
              description = "Native review application for local Git changes";
              homepage = "https://github.com/longbridge/gpui-kit";
              license = pkgs.lib.licenses.asl20;
              mainProgram = "proofread";
              platforms = pkgs.lib.platforms.linux;
            };
          }
        );
    in
    {
      packages = eachSystem (pkgs: {
        default = proofread pkgs;
        proofread = proofread pkgs;
      });

      apps = eachSystem (pkgs: {
        dev = {
          type = "app";
          meta.description = "Run the checkout with Cargo's incremental build cache";
          program = toString (
            pkgs.writeShellScript "proofread-dev" ''
              if [[ ! -f crates/proofread-app/Cargo.toml ]]; then
                echo 'Run nix run .#dev from the Proofread checkout root.' >&2
                exit 1
              fi
              export PROOFREAD_BUNDLED_PLUGINS="''${PROOFREAD_BUNDLED_PLUGINS:-$PWD/plugins}"
              exec nix develop . -c cargo run --locked -p proofread-app -- "$@"
            ''
          );
        };
        default = {
          type = "app";
          program = "${proofread pkgs}/bin/proofread";
          meta.description = "Run Proofread";
        };
      });

      devShells = eachSystem (pkgs: {
        default = pkgs.mkShell {
          buildInputs =
            with pkgs;
            [
              (rustToolchain pkgs)
              just
              cargo-nextest
              typos
              cargo-machete
              pkg-config
              python3
              wayland
              wayland-protocols
            ]
            ++ nativeLibraries pkgs;

          # The development session (`just ui-start`): a private headless sway,
          # and grim for its pictures. Tools only, so the build environment and
          # Cargo's fingerprints stay as they are.
          packages = with pkgs; [
            grim
            sway
          ];

          # Mesa's software Vulkan driver, which the session forces: the host's
          # own may need a newer glibc than the shell's and fail to load, which
          # leaves a hardware adapter that cannot draw to a headless sway.
          PROOFREAD_SOFTWARE_VULKAN_ICD = "${pkgs.mesa}/share/vulkan/icd.d/lvp_icd.${pkgs.stdenv.hostPlatform.uname.processor}.json";

          # GPUI loads Wayland and Vulkan by soname at runtime; a devShell does
          # not otherwise expose its build inputs to the dynamic loader.
          LD_LIBRARY_PATH = pkgs.lib.makeLibraryPath (nativeLibraries pkgs);

          # The theme's faces, as the package bundles them, on top of the host's
          # own font configuration.
          FONTCONFIG_FILE = pkgs.writeText "proofread-dev-fonts.conf" ''
            <?xml version="1.0"?>
            <!DOCTYPE fontconfig SYSTEM "urn:fontconfig:fonts.dtd">
            <fontconfig>
              <include ignore_missing="yes">/etc/fonts/fonts.conf</include>
              <include ignore_missing="yes" prefix="xdg">fontconfig/fonts.conf</include>
              <dir>${proofreadFonts pkgs}/share/fonts</dir>
            </fontconfig>
          '';

          shellHook = ''
            # Keep Cargo's registry cache and credentials out of the repository
            # and out of the user's configuration.
            export CARGO_HOME="''${XDG_CACHE_HOME:-$HOME/.cache}/proofread/cargo"
            echo "Proofread development shell: $(rustc --version), $(cargo --version)"
          '';
        };
      });

      formatter = eachSystem (pkgs: pkgs.nixfmt-rfc-style);
    };
}
