{
  description = "mcp-checklist — the MCP Repo Checklist as a shared flake module: toolchain pin, gates, protocol proof, furniture generators, conformance checks, MCPB bundle. Fleet standard, adopted 2027-01-01 (trial record: spina vs qudit). NTRanch twin of the qompassai/nix cell, homed in bespoke (Owner ruling 2027-01-01, Decision 113); the cardgen measurement app binds bespoke, the org's generator of record (Decision 105). Consumed via lib.mkChecklistModule; see README.md.";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/7a0f122f5090cf4c2ade2a13a0e229d4e19ba71f";
    rust-overlay = {
      url = "github:oxalica/rust-overlay/102d365c8b4fbe728b5d5342f0bcc4921334281e";
      inputs.nixpkgs.follows = "nixpkgs";
    };
    # Crane: the shared-dependency build form (buildDepsOnly ->
    # cargoArtifacts, reused by the package, clippy, and test
    # derivations). Pin of record from the estate's crane flakes
    # (broadside, phlow lock lineage, 2026-12-02).
    crane.url = "github:ipetkov/crane/73b980519cefc727a5f6cc8e5c0947a2f9be6edd";
    apache-license = {
      url = "https://www.apache.org/licenses/LICENSE-2.0.txt";
      flake = false;
    };
  };

  outputs =
    {
      self,
      nixpkgs,
      rust-overlay,
      crane,
      apache-license,
    }:
    {
      # mkChecklistModule: build the checklist module's outputs for one
      # consumer repo. Bindings are the trial's per-repo residue and
      # nothing more: the licence id + copyright line, the package
      # manifest (a workspace member's manifest for workspace repos),
      # the server's serve argument (null for a no-verb server), its
      # Apps surface URI and a read-only probe tool (where they
      # exist), the proof runs' environment and staged fixtures
      # (where the server needs runtime data to start), and the
      # in-tree card generator's verbs (null where the repo carries
      # no generator).
      # The consumer's own devShell (bacon carriage) stays in the
      # consumer flake; merge it into checks as `devShell` there.
      lib.mkChecklistModule =
        {
          pkgs,
          src,
          licenseSpdx,
          licenseCopyright,
          manifestPath ? "Cargo.toml",
          serveArg ? "mcp",
          appsUri ? null,
          probeTool ? null,
          proofEnv ? { },
          proofFixtures ? { },
          cardVerbs ? {
            card = "card";
            serverJson = "server-json";
          },
          mcpbAuthor ? "Nice Thoughts Ranch",
          extraCraneArgs ? { },
        }:
        let
          pkgs' = pkgs.extend rust-overlay.overlays.default;

          # Part 1: toolchain single-sourced from the consumer's
          # rust-toolchain.toml.
          toolchainFile = builtins.fromTOML (builtins.readFile (src + "/rust-toolchain.toml"));
          toolchainChannel = toolchainFile.toolchain.channel; # e.g. nightly-2026-10-30
          toolchainDate = builtins.substring 8 10 toolchainChannel; # 2026-10-30
          toolchain = pkgs'.rust-bin.nightly.${toolchainDate}.default.override {
            # Twin divergence from the qompassai cell, named: NTRanch
            # toolchain files are channel-only (bespoke's own included),
            # so a missing components list defaults to none instead of
            # failing evaluation. Consumers that declare components are
            # unaffected.
            extensions = toolchainFile.toolchain.components or [ ];
          };

          crate = (builtins.fromTOML (builtins.readFile (src + "/${manifestPath}"))).package;
          binName = crate.name;

          # A consumer passes its flake `self`, an attrset carrying
          # outPath; craneLib.path wants the plain path (builtins.path
          # rejects the extra sourceInfo attributes).
          srcPath = if builtins.isAttrs src then src.outPath else src;

          # Cold-cost cure: crane builds the dependency tree ONCE and
          # the package, clippy, and test derivations all reuse the
          # artifacts (the trial's pasted form compiled the tree three
          # times, ~323 s cold). Source filtering follows the estate's
          # crane form (broadside): Cargo sources plus the extensions
          # crates embed at build time.
          craneLib = (crane.mkLib pkgs').overrideToolchain toolchain;
          crateSrc = pkgs.lib.cleanSourceWith {
            src = craneLib.path srcPath;
            filter =
              path: type:
              (craneLib.filterCargoSources path type)
              || (
                type == "regular"
                && pkgs.lib.any (ext: pkgs.lib.hasSuffix ext (builtins.toString path)) [
                  ".json"
                  ".md"
                ]
              );
          };
          commonArgs = {
            src = crateSrc;
            strictDeps = true;
            pname = crate.name;
            version = crate.version;
          }
          // pkgs.lib.optionalAttrs (manifestPath != "Cargo.toml") {
            # Crane's cargoExtraArgs defaults to "--locked"; keep it.
            cargoExtraArgs = "--locked -p ${crate.name}";
          }
          // extraCraneArgs;
          cargoArtifacts = craneLib.buildDepsOnly commonArgs;
          pkg = craneLib.buildPackage (
            commonArgs
            // {
              inherit cargoArtifacts;
              doCheck = false;
            }
          );
          clippyDrv = craneLib.cargoClippy (
            commonArgs
            // {
              inherit cargoArtifacts;
              cargoClippyExtraArgs = "--all-targets --all-features -- -D warnings";
            }
          );
          testsDrv = craneLib.cargoTest (
            commonArgs
            // {
              inherit cargoArtifacts;
            }
          );

          conformance =
            mode: extra:
            pkgs.runCommand "checklist-${mode}"
              {
                nativeBuildInputs = [ pkgs.python3 ];
              }
              ''
                python3 ${self}/module/conformance.py ${mode} ${src} ${manifestPath} ${extra}
                touch $out
              '';

          mcpbManifest = pkgs.writeText "manifest.json" (
            builtins.toJSON {
              manifest_version = "0.3";
              name = (builtins.fromJSON (builtins.readFile (src + "/server.json"))).name;
              version = crate.version;
              description = crate.description;
              author.name = mcpbAuthor;
              server = {
                type = "binary";
                entry_point = binName;
                mcp_config = {
                  command = "./${binName}";
                  args = if serveArg == null then [ ] else [ serveArg ];
                  env = { };
                };
              };
            }
          );

          mcpb = pkgs.stdenv.mkDerivation {
            name = "${crate.name}-${crate.version}.mcpb";
            dontUnpack = true;
            nativeBuildInputs = [ pkgs.zip ];
            buildPhase = ''
              mkdir pkg
              cp ${pkg}/bin/${binName} pkg/${binName}
              cp ${mcpbManifest} pkg/manifest.json
              cd pkg && zip -r ../bundle.zip . && cd ..
            '';
            installPhase = ''
              cp bundle.zip $out
            '';
          };

          slotsyncApp = pkgs.writeShellApplication {
            name = "${crate.name}-slotsync";
            runtimeInputs = [ pkgs.python3 ];
            text = ''
              exec python3 ${self}/module/slotsync.py "''${1:-.}"
            '';
          };
          clientconfigApp = pkgs.writeShellApplication {
            name = "${crate.name}-clientconfig";
            runtimeInputs = [ pkgs.python3 ];
            text = ''
              exec python3 ${self}/module/clientconfig.py "''${1:-.}"
            '';
          };
          cardgenApp = pkgs.writeShellApplication {
            name = "${crate.name}-cardgen";
            runtimeInputs = [ ];
            text = ''
              outdir="''${1:-generated}"
              mkdir -p "$outdir"
              ${pkg}/bin/${binName} ${cardVerbs.card} > "$outdir/agent-card.json"
              ${pkg}/bin/${binName} ${cardVerbs.serverJson} > "$outdir/server.json"
              echo "wrote $outdir/agent-card.json and $outdir/server.json"
            '';
          };

          # proofFixtures maps a path in the proof run's working
          # directory to a path in the consumer's tree, staged before
          # the server launches — a server that loads runtime data at
          # startup (qudit's ./catalog) starts bare nowhere else.
          # proofEnv is exported verbatim over the same runs.
          proofFixtureCmds = pkgs.lib.concatStringsSep "\n" (
            pkgs.lib.mapAttrsToList (dest: rel: ''
              mkdir -p "./${builtins.dirOf dest}"
              cp -r "${src}/${rel}" "./${dest}"
            '') proofFixtures
          );

          proof =
            section:
            pkgs.runCommand "checklist-proof-${section}"
              (
                {
                  nativeBuildInputs = [ pkgs.python3 ];
                }
                // proofEnv
              )
              ''
                ${proofFixtureCmds}
                python3 ${self}/module/proto_driver.py ${pkg}/bin/${binName} ${
                  if serveArg == null then "-" else serveArg
                } ${section} ${if appsUri == null then "-" else appsUri} ${
                  if probeTool == null then "-" else probeTool
                }
                touch $out
              '';
        in
        {
          packages = {
            default = pkg;
            inherit mcpb;
          };

          checks = {
            toolchainPin = pkgs.runCommand "checklist-toolchain-pin" { } ''
              v="$(${toolchain}/bin/rustc --version)"
              echo "rust-toolchain.toml channel ${toolchainChannel} resolved: $v"
              case "$v" in
                *nightly*) ;;
                *) echo "FAIL toolchain is not the pinned nightly"; exit 1 ;;
              esac
              touch $out
            '';

            fmt =
              pkgs.runCommand "checklist-fmt"
                {
                  nativeBuildInputs = [
                    toolchain
                    pkgs.nixfmt-rfc-style
                  ];
                }
                ''
                  export CARGO_HOME="$TMPDIR/cargo-home"
                  mkdir -p "$CARGO_HOME"
                  cd ${src}
                  cargo fmt --check
                  nixfmt --check flake.nix
                  touch $out
                '';

            clippy = clippyDrv;
            unitTests = testsDrv;

            protocolProof = proof "protocol";
            instructionsLimits = proof "instructions";

            slotGate = conformance "slot-gate" "";
            gitignoreCoverage = conformance "gitignore" "";
            cargoConformance = conformance "cargo" "";
            cardJoin = conformance "card-join" "";
            citationZenodo = conformance "citation-zenodo" licenseSpdx;

            gitattributes = pkgs.runCommand "checklist-gitattributes" { } ''
              if [ ! -f ${src}/.gitattributes ]; then
                echo "FAIL .gitattributes missing (checklist section 7)"
                exit 1
              fi
              if ! cmp -s ${self}/gitattributes.txt ${src}/.gitattributes; then
                echo "FAIL .gitattributes differs from the canonical text:"
                diff ${self}/gitattributes.txt ${src}/.gitattributes || true
                exit 1
              fi
              echo "PASS .gitattributes is the canonical text"
              touch $out
            '';

            license =
              pkgs.runCommand "checklist-license"
                {
                  nativeBuildInputs = [ pkgs.python3 ];
                }
                ''
                  sed 's|Copyright \[yyyy\] \[name of copyright owner\]|${licenseCopyright}|' ${apache-license} > expected.txt
                  if ! cmp -s expected.txt ${src}/LICENSE; then
                    echo "FAIL LICENSE differs from the canonical Apache-2.0 text:"
                    diff expected.txt ${src}/LICENSE | head -20 || true
                    exit 1
                  fi
                  echo "PASS LICENSE is byte-identical to canonical Apache-2.0 (fleet copyright line)"
                  python3 ${self}/module/conformance.py license-join ${src} ${manifestPath} ${licenseSpdx}
                  touch $out
                '';
          }
          // pkgs.lib.optionalAttrs (cardVerbs != null) {
            # Part 3, server.json half: the in-tree generator's output
            # must round-trip the committed server.json. The agent-card
            # half is a measurement app only (two generators exist);
            # it is never a gate.
            furnitureGen =
              pkgs.runCommand "checklist-furniture-gen"
                {
                  nativeBuildInputs = [ pkgs.python3 ];
                }
                ''
                  ${pkg}/bin/${binName} ${cardVerbs.serverJson} > generated-server.json
                  python3 ${self}/module/conformance.py gen-roundtrip ${src} ${manifestPath} unused generated-server.json
                  touch $out
                '';
          };

          apps = {
            slotsync = {
              type = "app";
              program = "${slotsyncApp}/bin/${crate.name}-slotsync";
            };
            clientconfig = {
              type = "app";
              program = "${clientconfigApp}/bin/${crate.name}-clientconfig";
            };
          }
          // pkgs.lib.optionalAttrs (cardVerbs != null) {
            cardgen = {
              type = "app";
              program = "${cardgenApp}/bin/${crate.name}-cardgen";
            };
          };

          formatter = pkgs.writeShellApplication {
            name = "${crate.name}-fmt";
            runtimeInputs = [
              pkgs.nixfmt-rfc-style
              toolchain
            ];
            text = ''
              nixfmt flake.nix
              cargo fmt
            '';
          };
        };
    };
}
