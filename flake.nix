{
  inputs = {
    xnodeos.url = "github:Openmesh-Network/xnodeos/v2";
    nixpkgs.follows = "xnodeos/nixpkgs";

    domain-manager = {
      url = "path:./domain-manager";
      inputs.xnode-builders.follows = "xnodeos/xnode-builders";
    };
  };

  outputs = inputs: {
    nixosModules = {
      default =
        { pkgs, ... }@args:
        {
          imports = [
            inputs.xnodeos.nixosModules.app
            inputs.domain-manager.nixosModules.default
          ];

          config =
            let
              domain =
                if (builtins.pathExists "${args.config.xnode.xnode-config}/domain") then
                  builtins.readFile "${args.config.xnode.xnode-config}/domain"
                else
                  "";
            in
            {
              xnode.reverse-proxy.https = args.lib.mkIf (domain != "") {
                ${domain}."/".locations = [
                  { socket = args.config.services.domain-manager.settings.socket; }
                ];
              };

              services.xnode-auth.domains = args.lib.mkIf (domain != "") {
                ${domain} = {
                  locations = builtins.attrNames args.config.xnode.reverse-proxy.https.${domain};
                };
              };
            };
        };
    };
  };
}
