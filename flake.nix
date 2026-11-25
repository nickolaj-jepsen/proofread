{
  description = "Proofread — a native GPUI Kit review application";

  inputs.nixpkgs.url = "github:NixOS/nixpkgs/0dc498bfe49baeb18b0f9891e800b53bb2603193";

  outputs =
    { self, nixpkgs }:
    let
      systems = [
        "x86_64-linux"
        "aarch64-linux"
      ];
      eachSystem = f: nixpkgs.lib.genAttrs systems (system: f nixpkgs.legacyPackages.${system});

      # Libraries the GPUI Linux backend links against or loads at runtime.
      nativeLibraries =
        pkgs:
        with pkgs;
        [
          fontconfig
          freetype
          libx11
          libxcb
          libxcursor
          libxi
          libxkbcommon
          libxrandr
          vulkan-loader
          wayland
        ];

      proofread =
        pkgs:
        pkgs.rustPlatform.buildRustPackage {
          pname = "proofread";
          version = "0.1.0";
          src = self;

          cargoLock.lockFile = ./Cargo.lock;

          nativeBuildInputs = with pkgs; [
            makeWrapper
            pkg-config
          ];

          buildInputs = nativeLibraries pkgs ++ (with pkgs; [ wayland-protocols ]);

          # Wayland and Vulkan are opened by soname at runtime, and the bundled
          # font gives the packaged application a UI face independent of the
          # host's font packages.
          postInstall = ''
            wrapProgram $out/bin/proofread \
              --prefix LD_LIBRARY_PATH : ${pkgs.lib.makeLibraryPath (nativeLibraries pkgs)} \
              --prefix XDG_DATA_DIRS : ${pkgs.dejavu_fonts}/share
          '';

          meta = {
            description = "Native review application for local Git changes";
            homepage = "https://github.com/longbridge/gpui-kit";
            license = pkgs.lib.licenses.asl20;
            mainProgram = "proofread";
            platforms = pkgs.lib.platforms.linux;
          };
        };
    in
    {
      packages = eachSystem (pkgs: {
        default = proofread pkgs;
        proofread = proofread pkgs;
      });

      apps = eachSystem (pkgs: {
        default = {
          type = "app";
          program = "${proofread pkgs}/bin/proofread";
          meta.description = "Run Proofread";
        };
      });

      devShells = eachSystem (pkgs: {
        default = pkgs.mkShell {
          buildInputs = with pkgs; [
            cargo
            clippy
            pkg-config
            rustc
            rustfmt
            wayland
            wayland-protocols
          ]
          ++ nativeLibraries pkgs;

          # GPUI loads Wayland and Vulkan by soname at runtime; a devShell does
          # not otherwise expose its build inputs to the dynamic loader.
          LD_LIBRARY_PATH = pkgs.lib.makeLibraryPath (nativeLibraries pkgs);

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
