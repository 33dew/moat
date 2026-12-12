# SFTP logins

Out of the box, SFTP accepts a server token as the password. That suits a "copy this one-time password" button. For permanent credentials, your users' panel passwords or SSH keys, let Moat ask your panel:

```sh
moat config sftp_auth_url https://panel.example.com/moat/sftp
systemctl restart moat
```

On every login attempt Moat POSTs, signed like a [webhook](/panel/webhooks#verifying-the-signature):

```json
{ "username": "alice.mc1", "password": "…", "public_key": null, "ip": "203.0.113.7" }
```

or, for key authentication, `"password": null` and `"public_key": "ssh-ed25519 AAAA…"`.

Answer `200` to let the user in:

```json
{ "server": "mc1", "scopes": ["files"] }
```

`["files.read"]` gives read-only access. Any other status refuses the login. Moat waits up to 10 seconds for your answer.

## Rules for the callback

- **Verify the signature** before looking at the body.
- **Check ownership:** the username format is yours; `<user>.<server>` is a convention. Make sure the user may access the server you return.
- **Compare passwords in constant time** and use your normal password hashing.
- Moat blocks an address for 15 minutes after 10 failed passwords, whether the failure came from a token or from your callback.

## Example

```ts
app.post("/moat/sftp", express.raw({ type: "*/*" }), async (req, res) => {
  const login = await verifyWebhook(req.body, req.get("x-moat-signature"), process.env.MOAT_TOKEN);
  if (!login) return res.status(401).end();
  const [username, server] = login.username.split(".", 2);
  const user = await db.users.findByName(username);
  if (!user || !login.password || !(await argon2.verify(user.passwordHash, login.password))) return res.status(403).end();
  if (!(await db.servers.isOwnedBy(server, user.id))) return res.status(403).end();
  res.json({ server, scopes: ["files"] });
});
```

Python and PHP versions are in the [examples](/panel/examples).
