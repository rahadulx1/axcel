# Builds axcel with Nix: `nix-build`, then `./result/bin/axcel`. Install it
# with `nix-env -f . -i`, or add `pkgs.callPackage ./nix/package.nix { }` to
# a NixOS configuration. For a development shell use `nix-shell` (shell.nix).
{
  pkgs ? import <nixpkgs> { },
}:
pkgs.callPackage ./nix/package.nix { }
