# slens

Control for the switchable lenticular lens of the **Acer Predator SpatialLabs
View 27 (PSV27-2)** glasses-free 3D monitor, without the vendor's Windows
runtime. Unaffiliated with Acer, Dimenco or Leia; their names are used only to
describe compatibility.

## Status

`slens` switches the lens between 2D and 3D. Tested on macOS with one PSV27-2;
the code is meant to be portable to Linux and Windows but is untested there.

Switching the lens on does not by itself produce a 3D picture. That also needs
the left and right views woven for the panel and the viewer's eyes tracked,
which `slens` does not do yet.

## Use

```sh
cargo build --release
./target/release/slens list     # attached boards
./target/release/slens info     # firmware and state
./target/release/slens status   # is the lens on?
./target/release/slens on       # 3D
./target/release/slens off      # 2D
```

Device serials and chip IDs are hidden unless you pass `--show-ids`.

The monitor must be powered, and its USB data cable must be connected to this
computer. The video cable alone is not enough.

On Linux (untested), building needs the libudev headers. ModemManager may probe
the port with its own commands, so tell it to keep away with a udev rule:

```
ATTRS{idVendor}=="354b", ATTRS{idProduct}=="0116", ENV{ID_MM_DEVICE_IGNORE}="1"
```

## Protocol

The lens controller ("SR Lens Switch Board", USB `354b:0116`) is a CDC-ACM
serial device.

- **Port:** 19200 8N1, RTS asserted, DTR de-asserted. Commands end in `\r`;
  replies end in `\r\nOK\r\n` or an `ERROR...` line.
- **Idle console:** `S` starts the `SR+` session. `U` is the bootloader and
  **must never be sent**; it may brick the board. `slens-core` has a closed set
  of commands and no way to send anything else.
- **Session:** after `S` the board re-enumerates on USB, so the port has to be
  reopened.
- **`SR+INFO`:** versions, chip IDs, `Authenticated`, `Lens enabled`.
- **Login:** a mutual challenge-response: `SR+NONCE=<ours>`, `SR+AUTH`,
  `SR+NONCE`, `SR+AUTH=<response>`. It lasts until the board leaves the USB bus.
- **Lens:** `SR+LENS=1`, `SR+LENS=0`, `SR+LENS` (read).

## Development

```sh
cargo test --workspace          # no hardware needed
cargo clippy --workspace --all-targets -- -D warnings
```

- `crates/slens-core`: discovery, protocol, login
- `crates/slens-render`: weaving and the full-screen output (macOS only so far)
- `crates/slens-cli`: the `slens` binary

The login code can also be checked against real captured logins, with
`cargo test -p slens-core -- --ignored`. Put them in the git-ignored
`local/auth-vectors.txt`, as hex: `chip <16 bytes>`, `sechip <16 bytes>`, then
`vector <64-byte board nonce> <32-byte response>` lines.

## Credits

The login response is ported from
[Fulviuus/macdissey-3d](https://github.com/Fulviuus/macdissey-3d) (MIT); the
licence notice is in `crates/slens-core/src/auth.rs`. The rest is written from
USB captures of the author's own monitor.
