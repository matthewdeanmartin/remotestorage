# App launcher and one-page website mini app

## Launch from your storage

The Angular manager opens on **App launcher**. It includes two working local
mini apps: **Notes sync demo** and **One-page website**. Add your own shortcuts
with an app name and its starting URL. Each person's saved apps persist across
restarts; regular users only manage their own list. Administrators can manage
another account's list using the account selector.

Opening a card adds exactly one URL-fragment parameter:

```text
https://app.example/#remotestorage=alice%40storage.example
```

This implements the provider's storage-first handoff in draft 27 section 11.
The address is a hint, not a credential. No token or existing app authorization
is sent. The receiving app confirms the suggested account and performs ordinary
discovery/authorization. The included mini apps implement confirmation, cancel,
and the normal S256 authorization-code flow. If a storage hint accompanies a
token, state, or code in the URL, those accompanying credentials are ignored.

Saved shortcuts accept HTTPS and HTTP loopback URLs. Use the starting URL
without an existing fragment or authorization parameters. Names are limited
to 80 characters, URLs to 4 KiB, and each account can save up to 64 shortcuts.
Removing a shortcut doesn't revoke app access; use **Connected apps** for that.
Third-party apps must implement the storage-first hint themselves.

## Make a tiny website

1. Open **One-page website** from the launcher (or visit `/author`).
2. Confirm your account and approve the `www:rw` category permission.
3. Edit the starter HTML and use **Update preview**.
4. Click **Save & publish**, then **Open published page**.

The app stores one HTML document through the standard remoteStorage API:

```text
/storage/alice/public/www/default/index.html
```

It doesn't use the manager's privileged file API. Its token is scoped to
`www:rw`, which covers `/www/` and `/public/www/`; it cannot change notes or
other categories. Tokens remain in the mini app tab's sessionStorage. Load and
save use ETags; a concurrent edit returns a visible conflict instead of being
overwritten. A successful save publishes immediately. To unpublish, delete the
document using the manager.

The preview iframe is sandboxed and does not execute scripts. Published pages
can execute their own scripts and serve relative assets from their public
folder, on a distinct web origin. The default local published URL is:

```text
http://127.0.0.1:8096/alice/
```

Anyone who can reach that URL can read it without a storage token. The desktop
publisher only listens on loopback, like the desktop storage server. A separate
browser context with no account cookies can view a published page. Private
storage paths are never published. Published content has no management CORS
permissions, and its CSP blocks outbound connections/forms. The raw storage
interface retains its restrictive sandbox policy for uploaded documents.

This is a deliberately small local publishing adapter: `/USER/` maps to that
user's `public/www/default/index.html`. It is **not** the whole historical
web-authoring proposal: there are no custom user domains, per-folder numeric
port mappings, or canonical WebFinger web-authoring advertisement. Publishing
configuration comes from `/author/config`; we do not advertise unsupported
standard extension semantics. There is no comments/forks/revision-browser UI.

## Run and configure

`make run` and `make start` launch both servers. The additional settings are:

| Setting | Default |
| --- | --- |
| `RS_PUBLISH_ADDR` | `127.0.0.1:8096` |
| `RS_PUBLISH_ORIGIN` | `http://` plus the publishing address |

The publishing origin must differ from `RS_ORIGIN`; desktop publishing uses
HTTP loopback. When running multiple development servers, give each publisher
its own port. Tests allocate both ports automatically.

The acceptance gate includes shortcut persistence/ownership/CSRF, launch URL
validation, account confirmation/cancellation, published anonymous rendering,
publisher restart persistence, storage-scope enforcement and stale-write
conflicts. The app catalog and published documents share the existing atomic
manifest store; existing data is preserved when adding an empty launcher list.
