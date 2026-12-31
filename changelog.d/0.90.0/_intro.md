**Read this before updating a server you run.** Tokens are made with a new key, and those made with the old one are refused. Nobody is signed out, and passwords, API keys, app passwords, authenticator apps and passkeys carry on.

- **Back up the database and the whole `auth` directory first**, and again once the new server has started, since that is when it makes `auth/server.key`. With sign-in on, a server does not start on a `server.key` that is not its database's.
- **Update the server before the apps.** Until the server and both apps are updated, a person's devices are strangers to each other on the local network, though not through the server.
- **Connect each MCP client again, once.** Remove the connection in the client and add it back.
- **Send open invites again.** Links and QR codes already sent stop working.
- **Going back to 0.89.1 works while `auth/ed25519.pem` is there, so keep it.** MCP clients are then connected and invites sent once more, and a passkey made with ML-DSA does not sign in. Without that file, app passwords and authenticator apps do not work on the older version, and those set up there stop working after updating again.

The [upgrade guide](https://koan.rocks/docs/authentication/#upgrading-from-ed25519) has the details.

On a Mac, ⌘W now closes the window in front, and ⌘Q works in every window.
