# Judas

Watch a Tapo camera from a Linux desktop. *Judas* is French for a door's peephole. The video comes
straight over the local network; TP-Link's cloud only serves to sign in.

Written for a battery camera, the TC82, and tested with that one only. Not affiliated with TP-Link.

- `judas`: GTK4/libadwaita app. Live view with sound, HD or light, pictures, MP4 recordings, full
  screen (F11 or double click). It finds the camera by itself when its address changes, and pauses
  after 5 minutes to spare a battery (can be turned off in the menu). English, or French when the
  system language is French.
- `tapo-stream`: the same stream on the command line, as MPEG-TS (`tapo-stream --help`). It signs in
  with the account password only, see below.

## Install

Needs GTK 4.18, libadwaita 1.8, `ffmpeg` and `pw-cat` (PipeWire).

```sh
cargo install --path crates/desktop --locked
install -Dm644 data/be.valuya.Judas.svg ~/.local/share/icons/hicolor/scalable/apps/be.valuya.Judas.svg
sed "s|^Exec=judas|Exec=$HOME/.cargo/bin/judas|" data/be.valuya.Judas.desktop \
  > ~/.local/share/applications/be.valuya.Judas.desktop
```

## Signing in

There are two ways, and the app tries the first when it can.

**Email and password**, like the Tapo app. TP-Link's cloud gives an access token for each camera of
the account, and that token opens the camera on the local network. If the account uses two-step
verification, a code is asked for once. Whether every camera model and firmware gets a token is not
known.

This way needs the pair of keys the Tapo app signs its requests with. They are TP-Link's, so they are
not in this repository. Put them in `~/.config/judas/tapo-app.json`:

```json
{ "access_key": "…", "secret": "…" }
```

They are two 32-character hexadecimal constants in the Tapo Android app: decompile it, for example
with [jadx](https://github.com/skylot/jadx), and look for the class that builds the `X-Authorization`
header (`AccessKey=…, Signature=…`), then for what it is created with.

**Password only**, leaving the email empty: no cloud at all, but the camera needs *Third-Party
Compatibility*, in the Tapo app under Me › Third-Party Services. It is the password of the TP-Link
account; there is no user name to give.

**Movements**: while the app is open and signed in with an email, it asks TP-Link's cloud every 30
seconds what the cameras noticed. Only what the Tapo app is set to notify about is there.

**Journal** (Ctrl+J): movements, looks and notes, with a search and one page at a time. It is a SQLite
database in `~/.local/share/judas`, beside its pictures and sounds; nothing is sent anywhere.

Without the window:

```sh
judas --journal   # the journal alone, the camera stays closed
judas --events    # print and write down each new movement, the camera stays closed
judas --look      # keep a picture and 5 seconds of sound, then close the camera
judas --note "Both hens are in" 12   # say what entry 12 shows
judas --battery   # what is left, without waking the camera up
```

The app keeps only hashes of the password, tokens and the TP-Link session, in the desktop keyring. Those hashes open the
cameras, so they are as private as the password. The password itself goes to TP-Link when signing in
with an email address, as it does from the Tapo app.

Pictures go to `~/Pictures/Judas` and recordings to `~/Videos/Judas`, or wherever the desktop puts
pictures and videos.

## Google TV

`android/` is an app for Google TV and Android TV: the events of the last 7 days, the battery and the
live view. The camera is only open while the live view is on the screen, and for 5 minutes at most
without a key press. It needs the Android SDK and NDK, and `cargo-ndk`:

```sh
cd android && ANDROID_HOME=~/Android/Sdk ./gradlew assembleRelease
adb connect <television>:<port> && adb install app/build/outputs/apk/release/app-release.apk
```

The build copies `~/.config/judas/tapo-app.json` into the APK when it is there: such an APK holds
TP-Link's keys, so keep it for yourself. Without it only the password sign-in works.

## Protocol

The camera runs an HTTP service on TCP 8800. Read from the Tapo Android app
(`com.tplink.iot` 3.20.754 and 3.23.114) and checked against
[go2rtc](https://github.com/AlexxIT/go2rtc) and [pytapo](https://github.com/JurajNyiri/pytapo).

1. `POST /stream` answers `401` with a Digest challenge carrying `encrypt_type`.
2. The user is `admin`; its password is the access token of the camera or the account password,
   hashed in uppercase hexadecimal: SHA-256 when `encrypt_type="3"`, MD5 otherwise. Some firmware
   announces 3 and takes only MD5. The Digest hashes themselves are lowercase.
3. The `200` answer carries `Key-Exchange: … nonce="…"`. Media keys: `key = MD5(nonce:password)`,
   `iv = MD5(username:nonce)`.
4. The client sends a `preview` request as a multipart part on the same socket.
5. The camera sends parts. Those marked `X-If-Encrypt: 1` are AES-128-CBC with PKCS#7 padding, the
   IV starting over at each part. `video/mp2t` parts are MPEG-TS: H.264, and G.711 sound under
   private stream types (`0x90` A-law 8 kHz, `0x91` µ-law 16 kHz) that players ignore.

The token is the `localAccessToken` of the camera in the account's device list (`GET /v2/things`),
read after `getAccountStatusAndUrl`, `login` and `getAppServiceUrl`; see `src/cloud.rs`.

Not covered yet: watching from outside the home, which the Tapo app does with a direct connection
through the router or a relay of TP-Link.

## Develop

```sh
cargo test --workspace
JUDAS_APP_KEYS=~/.config/judas/tapo-app.json cargo test --test cloud -- --ignored  # reaches TP-Link
python3 mock_camera.py 18800   # a pretend camera: address 127.0.0.1:18800, password "cocotte"
```
