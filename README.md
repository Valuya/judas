# Poulailler

Watch a Tapo battery camera (a TC82, in the henhouse) from a Linux desktop, straight over the
local network: no phone, no cloud.

- `poulailler`: GTK4/libadwaita app. Live view with sound, HD or light, pictures, MP4
  recordings, full screen (F11 or double click). It finds the camera by itself when its address
  changes, and pauses after 5 minutes to spare the camera's battery (can be turned off in the
  menu). English, or French when the system language is French.
- `tapo-stream`: the same stream on the command line, as MPEG-TS (`tapo-stream --help`).

## Install

Needs GTK 4.18, libadwaita 1.8, `ffmpeg` and `pw-cat` (PipeWire).

```sh
cargo install --path crates/desktop --locked
install -Dm644 data/be.valuya.Poulailler.svg ~/.local/share/icons/hicolor/scalable/apps/be.valuya.Poulailler.svg
sed "s|^Exec=poulailler|Exec=$HOME/.cargo/bin/poulailler|" data/be.valuya.Poulailler.desktop \
  > ~/.local/share/applications/be.valuya.Poulailler.desktop
```

## Signing in

The camera wants the password of the **TP-Link account** (the Tapo app's), not a camera account:
battery models have none. The app keeps only its SHA-256 and MD5 hashes, in the desktop keyring.
Those hashes open the camera, so they are as private as the password.

If the right password is refused, turn on *Third-Party Compatibility* in the Tapo app
(Me › Third-Party Services).

Pictures go to `~/Pictures/Poulailler` and recordings to `~/Videos/Poulailler`, or wherever the
desktop puts pictures and videos.

## Protocol

The camera runs an HTTP service on TCP 8800. Read from the Tapo Android app
(`com.tplink.iot` 3.20.754) and checked against
[go2rtc](https://github.com/AlexxIT/go2rtc) and [pytapo](https://github.com/JurajNyiri/pytapo).

1. `POST /stream` answers `401` with a Digest challenge carrying `encrypt_type`.
2. The user is `admin`; its password is the account password hashed in uppercase hexadecimal:
   SHA-256 when `encrypt_type="3"`, MD5 otherwise. Some firmware announces 3 and takes only MD5.
   The Digest hashes themselves are lowercase.
3. The `200` answer carries `Key-Exchange: … nonce="…"`. Media keys: `key = MD5(nonce:password)`,
   `iv = MD5(username:nonce)`.
4. The client sends a `preview` request as a multipart part on the same socket.
5. The camera sends parts. Those marked `X-If-Encrypt: 1` are AES-128-CBC with PKCS#7 padding, the
   IV starting over at each part. `video/mp2t` parts are MPEG-TS: H.264, and G.711 sound under
   private stream types (`0x90` A-law 8 kHz, `0x91` µ-law 16 kHz) that players ignore.

Not covered: watching from outside the home. The Tapo app does it through TP-Link's cloud.

## Develop

```sh
cargo test --workspace
python3 mock_camera.py 18800   # a pretend camera: address 127.0.0.1:18800, password "cocotte"
```
