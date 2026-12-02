# #305 static removal evidence

Prospective parent b0281806e2f856c44a8d26feabe13c0062a72634; current main lock snapshot contained 346 package nodes. All original references resolved uniquely and all nodes were reachable from gg-core. Removing only the root interprocess edge left 332 reachable packages. The candidate removes exactly these 14 unreachable nodes:

- doctest-file 1.0.0
- interprocess 2.2.3
- recvmsg 1.0.0
- widestring 1.2.1
- windows-sys 0.52.0
- windows-targets 0.52.6
- windows_aarch64_gnullvm 0.52.6
- windows_aarch64_msvc 0.52.6
- windows_i686_gnu 0.52.6
- windows_i686_gnullvm 0.52.6
- windows_i686_msvc 0.52.6
- windows_x86_64_gnu 0.52.6
- windows_x86_64_gnullvm 0.52.6
- windows_x86_64_msvc 0.52.6

Normalized 12 version-qualified dependency references only where a unique name remains. Independently reconstructed the candidate graph: all 332 nodes reachable, every reference unique, retained package metadata (including version and checksum) unchanged, and all retained semantic dependency edges identical except the single root interprocess edge. No production Rust, feature, security policy or workflow changes.

NOT RUN: exact complete source scan, Cargo resolver, locked build/test, fuzz lock regeneration, cargo-deny, independent review and native IPC acceptance. This branch must be reconciled with actual #314/main including the pin-project-lite correction; do not replace the integrated lock wholesale. The existing fuzz lock is not modified because it is independently stale and requires Cargo regeneration. No authorization to merge or release.
