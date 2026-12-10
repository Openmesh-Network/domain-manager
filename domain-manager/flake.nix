{
  description = "PostgreSQL-backed DNS record management for (sub)domains";

  inputs = {
    xnode-builders.url = "github:Openmesh-Network/xnode-builders";
    nixpkgs.follows = "xnode-builders/nixpkgs";
  };

  outputs =
    inputs:
    inputs.xnode-builders.lib.builders.auto {
      src = ./.;

      getArgs =
        { pkgs, ... }:
        let
          craneLib = inputs.xnode-builders.inputs.crane.mkLib pkgs;
          source = pkgs.lib.fileset.toSource {
            root = ./.;
            fileset = pkgs.lib.fileset.unions [
              (craneLib.fileset.commonCargoSources ./.)
              ./migrations
            ];
          };
        in
        {
          override = {
            package.crane.buildPackage.src = source;
            check.crane.buildPackage.src = source;
            check.crane.cargoFmt.src = source;
          };
        };

      module = {
        storage = false;

        options =
          { cfg, lib, ... }:
          {
            unit = {
              runtimeDirectory = {
                enable = {
                  option = {
                    type = lib.types.bool;
                    default = true;
                    description = ''
                      Create the runtime directory holding the API socket.
                    '';
                  };
                  does =
                    { value, service, ... }:
                    lib.mkIf value (service {
                      serviceConfig.RuntimeDirectory = "domain-manager";
                    });
                };

                mode = {
                  option = {
                    type = lib.types.int;
                    default = 0700;
                    description = ''
                      Mode of the API socket runtime directory.
                    '';
                  };
                  does =
                    { value, service, ... }:
                    service {
                      serviceConfig.RuntimeDirectoryMode = value;
                    };
                };
              };
            };

            socket = {
              option = {
                type = lib.types.path;
                default = "/run/domain-manager/domain-manager.sock";
                description = ''
                  Unix socket the HTTP API listens on.
                '';
              };
              does =
                { value, service, ... }:
                service {
                  environment.SOCKET = value;
                };
            };

            domain = {
              option = {
                type = lib.types.str;
                default = "";
                example = "example.com";
                description = ''
                  Base domain whose (sub)domains and their DNS records are managed.
                '';
              };
              does =
                { value, service, ... }:
                service {
                  environment.DOMAIN = value;
                };
            };

            verbosity = {
              option = {
                type = lib.types.str;
                default = "info";
                description = ''
                  Value of RUST_LOG for the API service.
                '';
              };
              does =
                { value, service, ... }:
                service {
                  environment.RUST_LOG = value;
                };
            };

            database = {
              url = {
                option = {
                  type = lib.types.str;
                  example = "postgres://domain-manager@localhost/domain-manager?host=/run/postgresql";
                  description = ''
                    PostgreSQL connection URL used by the API and migration unit.
                  '';
                };
                does =
                  { value, service, ... }:
                  lib.mkMerge [
                    (service {
                      environment.DATABASE_URL = value;
                    })
                    {
                      systemd.services.domain-manager-migrate = {
                        description = "Apply domain-manager database migrations";
                        wantedBy = [ "multi-user.target" ];
                        serviceConfig = {
                          Type = "oneshot";
                          RemainAfterExit = true;
                          User = "domain-manager";
                          Group = "domain-manager";
                          ExecStart = "${lib.getExe' cfg.package "domain-manager"} migrate";
                        };
                        environment.DATABASE_URL = value;
                      };

                      systemd.services.domain-manager = {
                        wants = [ "domain-manager-migrate.service" ];
                        after = [ "domain-manager-migrate.service" ];
                      };

                      systemd.services.coredns = lib.mkIf (cfg.domain != "") {
                        wants = [
                          "postgresql.target"
                          "domain-manager-migrate.service"
                        ];
                        after = [
                          "postgresql.target"
                          "domain-manager-migrate.service"
                        ];
                      };
                    }
                  ];
              };

              local = {
                postgres = {
                  option = {
                    type = lib.types.bool;
                    default = true;
                    description = ''
                      Configure a local PostgreSQL database with peer authentication.
                    '';
                  };
                  does =
                    {
                      value,
                      service,
                      config,
                      ...
                    }:
                    lib.mkIf value (
                      lib.mkMerge [
                        (service {
                          after = [ "postgresql.target" ];
                        })
                        {
                          services.postgresql = {
                            enable = true;
                            ensureDatabases = [ "domain-manager" ];
                            ensureUsers = [
                              {
                                name = "domain-manager";
                                ensureDBOwnership = true;
                              }
                              {
                                name = "xnode-dns";
                              }
                            ];
                          };

                          systemd.services.domain-manager-migrate = {
                            wants = [ "postgresql.target" ];
                            after = [ "postgresql.target" ];
                          };
                        }
                        (config {
                          database.url = "postgres://domain-manager@localhost/domain-manager?host=/run/postgresql";
                        })
                      ]
                    );
                };
              };
            };

            dns = {
              plugins = {
                option = {
                  type = lib.types.listOf lib.types.attrs;
                  default = [
                    {
                      name = "pdsql";
                      repo = "github.com/wenerme/coredns-pdsql";
                      version = "e38d2e920da88b72654f5bf501277c22c1b1a962";
                    }
                  ];
                  description = ''
                    CoreDNS external plugins required by this service.
                  '';
                };
                does =
                  { value, ... }:
                  lib.mkIf (cfg.domain != "") {
                    xnode.dns.plugins = value;
                  };
              };

              vendorHash = {
                option = {
                  type = lib.types.str;
                  default = "sha256-9uzUYzyBOJD4CkwjaJIXbplcyIuRKJRmCsOI6jx1Z9Q=";
                  description = ''
                    Vendor hash for XnodeOS CoreDNS with Yggdrasil and this service's plugins.
                  '';
                };
                does =
                  { value, ... }:
                  lib.mkIf (cfg.domain != "") {
                    xnode.dns.vendorHash = lib.mkForce value;
                  };
              };

              zone = {
                plugins = {
                  option = {
                    type = lib.types.lines;
                    default = ''
                      pdsql postgres "postgres://xnode-dns@localhost/domain-manager?host=/run/postgresql"
                    '';
                    description = ''
                      CoreDNS plugin block for the authoritative service domain.
                    '';
                  };
                  does =
                    { value, ... }:
                    lib.mkIf (cfg.domain != "") {
                      xnode.dns.zones.${cfg.domain}.plugins = value;
                    };
                };
              };
            };
          };
      };
    };
}
