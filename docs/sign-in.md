# Sign-in

A seller signs in one of two ways: with a link sent to their email address, or with their Google account. Either way the server answers with a session cookie, and from then on `GET /api/me` says who is signed in. The account is made the first time an address or a Google account signs in, so there is no sign-up, and the email link needs no setup at all on a development checkout.

## The two paths

| | Email link | Google |
|---|---|---|
| The seller | types an email address and opens the mail | taps "Sign in with Google" |
| The server checks | a random token that works once, within 10 minutes | Google's signed credential: its signature, audience, issuer, and expiry |
| Lands on | the page they were sent to sign in from | `/` |
| Needs in production | `LEADBUZZ_RESEND_API_KEY` and `LEADBUZZ_EMAIL_FROM` | `LEADBUZZ_GOOGLE_CLIENT_ID` |

**Email link.** The address goes to `POST /api/auth/magic-link`, which answers 202 for every address that looks like one, whether or not an account exists, so the answer says nothing about who has one. The mail holds a link with a random token in it, and the server keeps only the token's hash. The link opens a page with one button, "Continue", and only its tap consumes the link, so a mail scanner that opens the link first spends nothing. A link works once, for at most `LEADBUZZ_MAGIC_LINK_TTL_MINUTES` (10 by default). After "Continue" the seller is back on the page they were sent from, when that is a path on this site; anything else lands on `/`. Asking is limited per network address and per email address, and a request over a limit answers 429 with the wait in the `Retry-After` header.

**Google.** The button is Google's own, in redirect mode: Google sends the credential on to `POST /api/auth/google` on this origin, and the server checks it against Google's public keys, with the client ID as the audience. A credential is accepted once. Its address must be one Google has verified. A Google account signs into the account with the same address only where Google vouches for that address: `@gmail.com`, or an account that carries a `hd` claim. Anywhere else, if the address already belongs to an account that never used Google, the seller is told to use the email link instead. A new address makes an account. The page's content security policy and its `Cross-Origin-Opener-Policy` header are set for Google's script already.

## What a session is

Both paths end in the cookie `leadbuzz_session`: `HttpOnly`, `SameSite=Lax`, and `Secure` in production. It lasts `LEADBUZZ_SESSION_TTL_HOURS` from the sign-in (720 by default, which is 30 days) and is never extended. The session ends at sign-out, by `POST /api/auth/logout`, and when the account is deleted.

## Try it locally

In development, with no Resend key, the mail is written to the server's log instead of being sent. With the setup in [Getting started](getting-started.md) done:

1. Start both servers:

   ```sh
   just dev
   ```

2. Note the address printed after `Local:`. `.env.example` sets `LEADBUZZ_PUBLIC_ORIGIN` to `http://127.0.0.1:5173`, and the Vite dev server listens on `localhost`, which resolves to `127.0.0.1` on some machines and to `::1` on others. Where the printed address is `http://localhost:5173`, set the key in `.env` to that and start `just dev` again: the server refuses a state-changing request from any other origin, and builds every link from it.

3. Open that address in a browser, tap "Sign in", type an email address such as `ada@example.com`, and tap "Send a sign-in link".

4. In the terminal running `just dev`, find the line that starts `sign-in mail, written here for development:`. The mail's text follows it, with the link on its own line three lines below. Open the link in the same browser.

5. Tap "Continue". The home page says "Signed in as" with the address, and `/settings` opens.

`just e2e` runs this flow without a browser to drive: its sign-in spec asks for a link and reads it from the server's log file, which the recipe hands to Playwright (see [Getting started](getting-started.md)).

Google is off unless a client ID is set. To try the button locally, put a client ID in `LEADBUZZ_GOOGLE_CLIENT_ID` in `.env` and give that client the local origin, as the next section says for the live one. Google's page on client IDs says that for local development `http://localhost` and `http://localhost:<port_number>` are the ones to add. The app then has to be opened at `http://localhost:5173`, with `LEADBUZZ_PUBLIC_ORIGIN` set to the same.

## Set up for production

Production requires the three keys below, and the server reads them from `/etc/leadbuzz/leadbuzz.env`, as [Deploying](deploy.md) describes.

### Google

The steps are Google's, from its page on getting a client ID, [developers.google.com/identity/gsi/web/guides/get-google-api-clientid](https://developers.google.com/identity/gsi/web/guides/get-google-api-clientid):

1. Open the Clients page of the Google Cloud Console and pick a project, or make one.
2. Tap "Create client" and choose "Web application" as the application type.
3. Under "Authorized JavaScript origins", add the origin the app is served from: the scheme and the host, and nothing else, such as `https://leadbuzz.example`.
4. Under "Authorized redirect URIs", add the same origin followed by `/api/auth/google`: `https://leadbuzz.example/api/auth/google`. This is where Google's button sends the credential, and it has to match exactly.
5. Copy the client ID, which ends in `.apps.googleusercontent.com`, into `LEADBUZZ_GOOGLE_CLIENT_ID`.

The consent screen's branding is set once per project, on the Branding page of the Google Auth Platform. This app has no client secret: the server checks each credential against Google's public keys, so there is none to keep.

### Resend

"You must add and verify at least one domain to send emails with Resend" ([resend.com/docs/dashboard/domains/introduction](https://resend.com/docs/dashboard/domains/introduction)).

1. **Verify a domain.** On the Domains page, tap "Add Domain", enter the domain or a subdomain of it, such as `updates.example.com`, and pick a region. Resend then shows the DKIM and SPF records to add at the DNS provider, as `TXT`, `MX`, or `CNAME` records. Resend says a domain "will often verify within 15 minutes", and that DNS changes can take up to 72 hours ([resend.com/docs/dashboard/domains/add-a-domain](https://resend.com/docs/dashboard/domains/add-a-domain)). Once the domain is verified, mail can be sent from any address on it.

2. **Create an API key.** On the API Keys page, create a key with a name. A key with `sending access` "can only send emails" ([resend.com/docs/api-reference/api-keys/create-api-key](https://resend.com/docs/api-reference/api-keys/create-api-key)), which is all the server does with it. "You cannot view or edit an API key value after it has been created", so copy it when it is shown ([resend.com/docs/dashboard/api-keys/introduction](https://resend.com/docs/dashboard/api-keys/introduction)).

3. **Put both in the environment file.** `LEADBUZZ_EMAIL_FROM` is the address the mail is sent from, as `name <address>`, and its domain is the verified one:

   ```text
   LEADBUZZ_RESEND_API_KEY=<the key>
   LEADBUZZ_EMAIL_FROM=leadbuzz <noreply@updates.example.com>
   ```

### Where each key goes

| Key | Goes in | What it is |
|---|---|---|
| `LEADBUZZ_PUBLIC_ORIGIN` | `.env` locally; the server's environment file | The origin the app is served from. It is in every link the mail carries, and it is the only origin a state-changing request may come from. Required everywhere |
| `LEADBUZZ_GOOGLE_CLIENT_ID` | `.env` for a local try; the server's environment file | Public by design: the browser is given it, by `GET /api/auth/config`, to draw the button |
| `LEADBUZZ_RESEND_API_KEY` | The server's environment file only | A secret, which sends the mail. It is never in the client, the repository, or a log |
| `LEADBUZZ_EMAIL_FROM` | The server's environment file | The address mail is sent from, on the verified domain |
| `LEADBUZZ_SESSION_TTL_HOURS` | Either | How long a session lasts; 720 by default |
| `LEADBUZZ_MAGIC_LINK_TTL_MINUTES` | Either | How long a link works; 10 by default, and at most |

Never commit `.env`, and never copy the server's environment file off the server. [Configuration](configuration.md) has every key with its rule.

## When a key is missing

- **Development, without the Resend key or the address to send from:** the mail is written to the server's log instead of sent, as above, so a link asked for works only from that log.
- **Development, without the client ID:** Google is off. `GET /api/auth/config` answers `{"google":null}`, the sign-in page shows the email form alone, and `POST /api/auth/google` answers 404.
- **Production, without any of the three:** the binary stops at startup with an error that names the key. On the server, the error is in the unit's log:

  ```sh
  sudo journalctl -u leadbuzz -n 50
  ```

A key that is set but refused is another matter: when Resend does not take a mail, the seller's request answers 503, "service unavailable", and the cause goes to the server's log as `a sign-in mail was not sent`.
