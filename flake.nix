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
      self,
      crane,
      nixpkgs,
      rust-overlay,
      ...
    }:
    let
      linuxSystems = [
        "x86_64-linux"
        "aarch64-linux"
      ];
      systems = linuxSystems ++ [
        "aarch64-darwin"
        "x86_64-darwin"
      ];
      eachSystem = f: nixpkgs.lib.genAttrs systems (system: f nixpkgs.legacyPackages.${system});

      rustToolchain =
        pkgs:
        (rust-overlay.lib.mkRustBin { } pkgs).stable."1.100.1".minimal.override {
          extensions = [
            "clippy"
            "rustfmt"
          ];
        };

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

      # What `just` needs on every system.
      devTools =
        pkgs: with pkgs; [
          (rustToolchain pkgs)
          just
          cargo-nextest
          typos
          cargo-machete
          python3
        ];

      # Keep Cargo's registry cache and credentials out of the repository and
      # out of the user's configuration.
      devShellHook = ''
        export CARGO_HOME="''${XDG_CACHE_HOME:-$HOME/.cache}/proofread/cargo"
        echo "Proofread development shell: $(rustc --version), $(cargo --version)"
      '';

      # GPUI draws with Metal and the system's own frameworks on macOS, which
      # the stdenv's SDK provides: no Wayland, Vulkan, fontconfig or sway.
      darwinDevShell =
        pkgs:
        pkgs.mkShell {
          buildInputs = devTools pkgs;
          # One of the login shells the remote helper's install commands are
          # tested under.
          packages = [ pkgs.fish ];
          # nix develop's TMPDIR is under /tmp, a link to /private/tmp, and the
          # tests compare the paths Git and the OS give back with the one they
          # made: give it the one spelling, as CI does with RUNNER_TEMP.
          shellHook = ''
            export TMPDIR="$(cd "$TMPDIR" && pwd -P)"
          ''
          + devShellHook;
        };

      linuxDevShell =
        pkgs:
        pkgs.mkShell {
          buildInputs =
            devTools pkgs
            ++ (with pkgs; [
              pkg-config
              wayland
              wayland-protocols
            ])
            ++ nativeLibraries pkgs;

          # The development session (`just ui-start`): a private headless sway,
          # and grim for its pictures; and fish, one of the login shells the
          # remote helper's install commands are tested under. Tools only, so
          # the build environment and Cargo's fingerprints stay as they are.
          packages = with pkgs; [
            fish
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

          FONTCONFIG_FILE = pkgs.writeText "proofread-dev-fonts.conf" ''
            <?xml version="1.0"?>
            <!DOCTYPE fontconfig SYSTEM "urn:fontconfig:fonts.dtd">
            <fontconfig>
              <include ignore_missing="yes">/etc/fonts/fonts.conf</include>
              <include ignore_missing="yes" prefix="xdg">fontconfig/fonts.conf</include>
              <dir>${proofreadFonts pkgs}/share/fonts</dir>
            </fontconfig>
          '';

          shellHook = devShellHook;
        };

      workspaceMeta = (builtins.fromTOML (builtins.readFile ./Cargo.toml)).workspace.package;

      workspaceSource = pkgs: {
        inherit (workspaceMeta) version;
        src = pkgs.lib.fileset.toSource {
          root = ./.;
          fileset = pkgs.lib.fileset.unions [
            ./Cargo.toml
            ./Cargo.lock
            ./crates
            ./fixtures
            ./plugins
          ];
        };
        # Keep the existing nixpkgs vendor cache as well as Crane's compiled cache.
        cargoVendorDir =
          let
            vendored = pkgs.rustPlatform.importCargoLock { lockFile = ./Cargo.lock; };
          in
          # Crane reads the source replacement from the folder's `config.toml`;
          # nixpkgs writes it to `.cargo/config.toml` with a relative
          # directory. Without it cargo fetches the crates from the registry.
          # The crates sit one folder down, where Crane looks for the sources
          # whose paths it strips from the binaries.
          #
          # quickjs-jit-sys's build script copies its C sources out of the
          # read-only store, keeping their mode, then patches the copies in
          # place, which fails. Its copy here makes them writable first.
          pkgs.runCommand "cargo-vendor-config" { } (
            ''
              mkdir -p $out/crates
              cp -P ${vendored}/* $out/crates/
              quickjs=$(basename ${vendored}/quickjs-jit-sys-*)
              rm $out/crates/$quickjs
              cp -rL --no-preserve=mode ${vendored}/$quickjs $out/crates/$quickjs
              substituteInPlace $out/crates/$quickjs/build.rs --replace-fail \
                '    quickjs_patch::apply_patch_set(out_dir, Path::new("patches"))' \
                '    for file in source_files.iter().chain(header_files.iter()).chain(integration_files.iter()) {
                      let copied = out_dir.join(file);
                      let mut permissions = fs::metadata(&copied).unwrap().permissions();
                      #[allow(clippy::permissions_set_readonly_false)]
                      permissions.set_readonly(false);
                      fs::set_permissions(&copied, permissions).unwrap();
                  }
                  quickjs_patch::apply_patch_set(out_dir, Path::new("patches"))'
              sed "s|^directory = \"cargo-vendor-dir\"$|directory = \"$out/crates\"|" \
                ${vendored}/.cargo/config.toml > $out/config.toml
            ''
            # gpui_platform_apple's build script reads gpui's sources from a
            # sibling folder named gpui, else from where `cargo metadata` puts
            # it, which fails offline. Its copy here names the vendored one.
            + pkgs.lib.optionalString pkgs.stdenv.hostPlatform.isDarwin ''
              apple=$(basename ${vendored}/gpui_platform_apple-*)
              gpui=$(basename ${vendored}/gpui-0.*)
              rm $out/crates/$apple
              cp -rL --no-preserve=mode ${vendored}/$apple $out/crates/$apple
              substituteInPlace $out/crates/$apple/build.rs --replace-fail \
                'manifest_dir.join("../gpui")' "manifest_dir.join(\"../$gpui\")"
            ''
          );
      };

      # The helper the app runs on a remote host over ssh: one static
      # x86_64-linux (musl) executable, so it runs on any Linux x86_64 host
      # whatever its libraries. libgit2 and zlib are compiled from the sources
      # libgit2-sys and libz-sys vendor (there is no pkg-config here, so
      # libgit2-sys falls back to its own copy) with the static musl compiler,
      # and linked into it.
      remoteHelperTarget = "x86_64-unknown-linux-musl";
      proofreadRemote =
        pkgs:
        let
          toolchain =
            p:
            (rust-overlay.lib.mkRustBin { } p).stable."1.100.1".minimal.override {
              targets = [ remoteHelperTarget ];
            };
          craneLib = (crane.mkLib pkgs).overrideToolchain toolchain;
          muslCc = pkgs.pkgsStatic.stdenv.cc;
          common = workspaceSource pkgs // {
            pname = "proofread-remote";
            strictDeps = true;
            cargoExtraArgs = "--locked -p proofread-remote";
            CARGO_BUILD_TARGET = remoteHelperTarget;
            CARGO_BUILD_RUSTFLAGS = "-C target-feature=+crt-static";
            CARGO_TARGET_X86_64_UNKNOWN_LINUX_MUSL_LINKER = "${muslCc}/bin/${muslCc.targetPrefix}cc";
            CC_x86_64_unknown_linux_musl = "${muslCc}/bin/${muslCc.targetPrefix}cc";
            AR_x86_64_unknown_linux_musl = "${muslCc}/bin/${muslCc.targetPrefix}ar";
            LIBZ_SYS_STATIC = "1";
          };
        in
        craneLib.buildPackage (
          common
          // {
            cargoArtifacts = craneLib.buildDepsOnly common;
            # Its tests clone a repository.
            nativeCheckInputs = [ pkgs.git ];
            meta = {
              description = "Proofread's helper, run on a remote host over ssh";
              homepage = workspaceMeta.repository;
              license = pkgs.lib.licenses.asl20;
              mainProgram = "proofread-remote";
              platforms = [ "x86_64-linux" ];
            };
          }
        );

      linuxProofread =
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

            # Wayland and Vulkan are opened by soname at runtime.
            postInstall =
              let
                bundledFonts = proofreadFonts pkgs;
                desktopItem = pkgs.makeDesktopItem {
                  name = "dev.proofread.Proofread";
                  desktopName = "Proofread";
                  genericName = "Code Review";
                  comment = "Review local Git changes and GitHub pull requests";
                  exec = "proofread %f";
                  terminal = false;
                  categories = [
                    "Development"
                    "RevisionControl"
                  ];
                  startupWMClass = "dev.proofread.Proofread";
                };
                remoteHelper = pkgs.lib.optionalString (
                  pkgs.stdenv.hostPlatform.system == "x86_64-linux"
                ) "--set-default PROOFREAD_REMOTE_HELPER ${proofreadRemote pkgs}/bin/proofread-remote";
              in
              ''
                mkdir -p $out/etc/fonts $out/share/applications
                cp ${desktopItem}/share/applications/* $out/share/applications/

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
                  --run ${pkgs.lib.escapeShellArg (builtins.readFile ./nix/session-environment.sh)} \
                  --prefix LD_LIBRARY_PATH : ${pkgs.lib.makeLibraryPath (nativeLibraries pkgs)} \
                  --prefix XDG_DATA_DIRS : ${bundledFonts}/share \
                  --set-default PROOFREAD_GIT "${pkgs.git}/bin/git" \
                  --set-default PROOFREAD_BWRAP "${pkgs.bubblewrap}/bin/bwrap" \
                  --set-default PROOFREAD_BUNDLED_PLUGINS "$out/share/proofread/plugins" \
                  --set-default FONTCONFIG_FILE "$out/etc/fonts/fonts.conf" \
                  ${remoteHelper}
              '';

            meta = {
              description = "Native review application for local Git changes";
              homepage = workspaceMeta.repository;
              license = pkgs.lib.licenses.asl20;
              mainProgram = "proofread";
              platforms = pkgs.lib.platforms.linux;
            };
          }
        );

      # Proofread.app, laid out as scripts/package-release.sh lays out the
      # release's, and bin/proofread, which runs the program in it. Nix's Git
      # goes in both: an app opened from the Dock or Finder has only the
      # system's PATH. No remote helper: it is a Linux program, built on Linux.
      darwinProofread =
        pkgs:
        let
          craneLib = (crane.mkLib pkgs).overrideToolchain rustToolchain;
          common = workspaceSource pkgs // {
            pname = "proofread";
            nativeBuildInputs = [ pkgs.pkg-config ];
            buildInputs = [ pkgs.libgit2 ];
          };
          git = "${pkgs.git}/bin/git";
          # macOS takes numbers and dots only: 0.1.0-main.12 is 0.1.0 there.
          plainVersion = builtins.head (pkgs.lib.splitString "-" workspaceMeta.version);
          infoPlist = pkgs.writeText "Info.plist" (
            pkgs.lib.generators.toPlist { escape = true; } {
              CFBundleName = "Proofread";
              CFBundleDisplayName = "Proofread";
              CFBundleIdentifier = "dev.proofread.Proofread";
              CFBundleExecutable = "proofread";
              CFBundlePackageType = "APPL";
              CFBundleInfoDictionaryVersion = "6.0";
              CFBundleShortVersionString = plainVersion;
              CFBundleVersion = plainVersion;
              LSApplicationCategoryType = "public.app-category.developer-tools";
              NSHighResolutionCapable = true;
              LSEnvironment.PROOFREAD_GIT = git;
            }
          );
        in
        craneLib.buildPackage (
          common
          // {
            cargoArtifacts = craneLib.buildDepsOnly common;
            cargoExtraArgs = "--locked -p proofread-app";
            nativeBuildInputs = common.nativeBuildInputs ++ [ pkgs.makeWrapper ];

            # The first-party plugins are found beside the program, in
            # Contents/Resources: what is installed there is what the release
            # trusts, as on Linux.
            postInstall = ''
              contents=$out/Applications/Proofread.app/Contents
              mkdir -p $contents/MacOS $contents/Resources
              mv $out/bin/proofread $contents/MacOS/proofread
              cp ${infoPlist} $contents/Info.plist
              cp -r --no-preserve=mode ${./plugins} $contents/Resources/plugins
              makeWrapper $contents/MacOS/proofread $out/bin/proofread \
                --set-default PROOFREAD_GIT ${git}
            '';

            meta = {
              description = "Native review application for local Git changes";
              homepage = workspaceMeta.repository;
              license = pkgs.lib.licenses.asl20;
              mainProgram = "proofread";
              platforms = pkgs.lib.platforms.darwin;
            };
          }
        );

      proofread =
        pkgs: if pkgs.stdenv.hostPlatform.isDarwin then darwinProofread pkgs else linuxProofread pkgs;
    in
    {
      packages = eachSystem (
        pkgs:
        {
          default = proofread pkgs;
          proofread = proofread pkgs;
        }
        // nixpkgs.lib.optionalAttrs (pkgs.stdenv.hostPlatform.system == "x86_64-linux") {
          proofread-remote = proofreadRemote pkgs;
        }
      );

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
              exec nix develop . -c cargo run --locked -p proofread-app -- --new-window "$@"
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
        default = if pkgs.stdenv.hostPlatform.isDarwin then darwinDevShell pkgs else linuxDevShell pkgs;
      });

      overlays = {
        default = self.overlays.proofread;
        proofread =
          _final: prev:
          nixpkgs.lib.optionalAttrs (self.packages ? ${prev.stdenv.hostPlatform.system}) (
            {
              proofread = self.packages.${prev.stdenv.hostPlatform.system}.proofread;
            }
            // nixpkgs.lib.optionalAttrs (prev.stdenv.hostPlatform.system == "x86_64-linux") {
              proofread-remote = self.packages.${prev.stdenv.hostPlatform.system}.proofread-remote;
            }
          );
      };

      nixosModules = {
        default = self.nixosModules.proofread;
        proofread = nixpkgs.lib.modules.importApply ./nix/nixos.nix { inherit self; };
      };

      homeModules = {
        default = self.homeModules.proofread;
        proofread = nixpkgs.lib.modules.importApply ./nix/home-manager.nix { inherit self; };
      };

      checks = eachSystem (
        pkgs:
        let
          moduleChecks = import ./nix/checks.nix {
            inherit self pkgs;
            inherit (nixpkgs) lib;
          };
        in
        {
          proofread = self.packages.${pkgs.stdenv.hostPlatform.system}.proofread;
          home-manager-module = pkgs.writeText "proofread-home-manager-module-check" moduleChecks.homeManager;
        }
        // nixpkgs.lib.optionalAttrs pkgs.stdenv.hostPlatform.isLinux {
          nixos-module = pkgs.writeText "proofread-nixos-module-check" moduleChecks.nixos;
        }
        // nixpkgs.lib.optionalAttrs (pkgs.stdenv.hostPlatform.system == "x86_64-linux") {
          proofread-remote = self.packages.${pkgs.stdenv.hostPlatform.system}.proofread-remote;
        }
      );

      formatter = eachSystem (pkgs: pkgs.nixfmt-tree);
    };
}
