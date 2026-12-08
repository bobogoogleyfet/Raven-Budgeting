# Signing the Android app

Android will only update an installed app with an APK signed by the same key.
A different key means uninstalling first, and uninstalling deletes the app's
private directory — the database with it. So a release build is signed with one
key kept on purpose, never with the machine's debug key, which is regenerated
whenever `~/.android` is lost.

## Where the key lives

Outside the repo, so `git clean`, a fresh clone and a worktree all find the
same key and none of them can delete it:

```
~/.config/raven-budgeting/android/
├── raven-release.jks   # PKCS12 keystore, alias "raven"
└── key.properties      # storeFile, storePassword, keyAlias, keyPassword
```

`RAVEN_KEY_PROPERTIES` points the build at a different `key.properties`.

`flutter build apk --release` fails if the file is missing rather than fall
back to the debug key. Debug builds (`flutter run`, the demo) need no key.

## Back it up

Both files, together, somewhere that is not this machine — a password manager
takes them as attachments. Losing them is losing the ability to update the
installed app without an uninstall; there is no recovery from Google or anyone
else.

## Making a key on a new machine

Only when there is no key to copy across — a new key strands every installed
copy signed with the old one.

```sh
D=~/.config/raven-budgeting/android
mkdir -p "$D" && chmod 700 "$D"
keytool -genkeypair -keystore "$D/raven-release.jks" -storetype PKCS12 \
  -alias raven -keyalg RSA -keysize 4096 -validity 36500
```

then write `key.properties` beside it:

```properties
storeFile=/home/<you>/.config/raven-budgeting/android/raven-release.jks
storePassword=<password>
keyPassword=<same password; PKCS12 has one>
keyAlias=raven
```
