# The connection between a device and your computer

This crate lets your phone or tablet use nook on your computer. The daemon of nook opens no port. The app on your computer does, once you turn devices on, and passes each connection on to the daemon.

## What it protects

**Only paired devices get in.** You pair a device with a code that your computer shows, as a QR code or as a link. A code works once and for five minutes, and a new one replaces the last. It contains a random token of 32 bytes, which is kept in memory only and is in no file and no log. After that, the device is known by a key of its own.

**Both sides know who the other one is.** The code contains the public key of your computer, so a device never talks to another computer that answers at the same address. Your computer looks up the key of the device in its list before it opens a connection to the daemon.

**Nobody in between can read or change anything.** The connection is encrypted with [Noise](https://noiseprotocol.org/noise.html), as the crate `snow` implements it: `Noise_IK_25519_ChaChaPoly_BLAKE2s` for a paired device, and `Noise_IKpsk2_25519_ChaChaPoly_BLAKE2s` with the token for pairing. A message that is changed, repeated, missing, or out of order ends the connection. Somebody who records the first message of a device and sends it again reaches nothing: your computer does nothing for a device before its first message after the handshake, which only the device can make.

**A paired device can do what you can do with nook.** It can approve and merge, start tasks, talk to agents, open terminals, and change settings, projects, and accounts. Only three things are left to the computer itself: no device may restart the daemon, speak as the program of an agent, or close the terminals of a device that was removed.

Your computer reads each line that a device sends as a request of the protocol, and writes it again from what it has read. So the daemon gets what was understood and nothing else.

**You can end it at once.** When you revoke a device or turn devices off, its connections are closed before the call returns, also in the middle of a handshake or a stream. The daemon gets nothing from it after that, except for what was passed on before. When you revoke a device, the terminals that it opened close too, and when you turn devices off, those that any device opened. [Security](../../../docs/security-model.md#the-terminal-of-a-person) says what can go on then. Your computer itself tells the daemon which device opens one.

**Strangers can hold little.** A connection has 10 seconds to prove whose it is, and at most 16 are open at once before that, 4 of them from the same address. With IPv6, a whole /64 network counts as one address. A key that is not in the list gets no answer that says why.

## What it does not protect against

- **A paired device can run anything as you.** Talking to an agent is enough for that. Pair only a device that you would also leave your computer with.
- **A device sees more than the state of your tasks.** It sees the logs, the command lines of agents, the names of your accounts, and the paths of your projects. A log or a command line can contain a secret.
- **Whoever gets the code before you use it can pair.** That can be somebody who photographs the screen within the five minutes, or an app that reads your clipboard. Your own device is then refused, and the other one is in the list of devices. Revoke it there. Scan the code inside the app of nook: another app on the phone can claim links that begin with `nook://`.
- **Whoever can use your unlocked device can do the same.** If you lose it, revoke it on your computer.
- **Programs that run as you on your computer, including agents, are trusted.** They can read the key of the computer and change the list of devices, as they can change the other files of nook. A device that one of them adds to the list counts once the app starts again.
- **Somebody in your network can keep your devices out.** With several addresses, they can hold the few connections that are open to strangers, or they can cut connections. They can also see that a device talks to your computer, when, and how much.

## How it works

The computer listens on port 47600, or on the next free one, and keeps the port that it has used. It listens on every network that it is in, so that a device can reach it at home and over a VPN such as Tailscale. The device tries every address in the code and keeps the one that answers. Your computer tells it about new ones each time it connects.

A device begins with one byte that says what it wants, `0x11` to connect and `0x12` to pair, and with the first message of the handshake. This byte is also in the prologue, so nobody can change it. Both messages of the handshake have an empty payload. Each message after that has its length in two bytes before it, and is data, a sign of life, the end of the data, or a word of this crate, such as the name of the computer, and the language, the appearance, and the motion that a person has chosen in the app there.

Each side says every 5 seconds that it is there if it has nothing else to send. After 15 seconds without a sign, the other side counts as gone.

Before the computer joins a device to the daemon, it asks the daemon for its version in a way for which no daemon stops. It goes on only if the version is the one that it knows itself, because it could not check what it does not understand. A hello that would make an idle daemon stop is answered by the computer.

The files are in `~/.nook/devices`, which only you can read. nook refuses it when an agent with a `kind` edits a file under `~/.nook` with its own tools, but it does not see what a program that the agent starts writes there.


- `computer.key`: the private key of the computer.
- `devices.json`: whether devices are turned on, the port, and for each device its name, public key, and when it was paired and last seen.
- `lock`: held while the app is open, so that no second one listens with the same key.

If a change cannot be saved, for example because the disk is full, it holds until the app is closed, and the app says so. Revoke the device again once there is room.

On the device, the app keeps the private key, in the Keychain on an iPhone or iPad.
