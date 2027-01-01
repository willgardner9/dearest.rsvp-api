# Guest identification: design

Date: 2027-01-01
Status: approved
Repositories: `dearest.rsvp-api` (this change), `dearest.rsvp-web` (later)
Related: [Product vision](../../product/vision.md)

## Intent

A guest must reply to an RSVP request for their own party. Most guests get their
invitation as a message, for example in WhatsApp. The message can hold a link for
their party. This replaces the PIN of the earlier vision.

## Goals

- Each party has a personal invite link. The guest types nothing.
- A guest without the link can find their party by name.
- A later method of identification does not change events or replies.

## Non-goals

- No events and no RSVP replies. Each gets its own design.
- No PIN.
- No rate limit. The feature is for convenience, not for security.
- No way to change or cancel the link of a party.

## Anti-goals

- A response to a guest never holds an email, a phone number or an address.
- A name search never gives a part match, and never gives the full guest list.

## Approaches

| Approach                 | Trade-off                                                     | Result     |
| ------------------------ | ------------------------------------------------------------- | ---------- |
| Name search only         | One link for all guests. It does not identify the guest well. | Rejected   |
| PIN for each party       | Identifies the party. The guest must type the PIN.            | Rejected   |
| Personal link and search | Most guests type nothing. The search helps all other guests.  | **Picked** |

## How a guest arrives

| Arrival         | Website access      | The party                            |
| --------------- | ------------------- | ------------------------------------ |
| Personal link   | No password         | The link selects it                  |
| Website address | Password, if set    | The guest types their full name      |

The link is `dearest.rsvp/to/<slug>?invite=<token>`. A person who gets a forwarded
link can reply for that party.

## Data

`parties` gets `invite_token` (text, not null, unique). A new party gets 16
random characters. The migration gives a token to each party that exists.

The site access levels are `open` and `password`. The migration removes `pin`.

## API

The public API adds `invite_token` to each party of
`GET`, `POST` and `PUT /tenants/{tenant_id}/parties`.

The internal port gets two routes for the `sites` server:

| Method and path                            | Purpose                             |
| ------------------------------------------ | ----------------------------------- |
| `GET /internal/sites/{slug}/invites/{token}` | The party of an invite link       |
| `POST /internal/sites/{slug}/party-lookup` | The parties with a guest of a name |

Each party in a response has its `id` and the `id` and `name` of each guest. Both
routes give `404` for a site that is not published. The link route gives `404` for
a token of a different wedding. The search gives an empty list for no match.

The name match ignores capital letters, accents and extra spaces. Letters that are
not an accented form of a different letter, such as `ø`, must match as typed.

## Extension

Each method of identification ends with a party. Events and replies use the party
only. A new method adds a route that finds a party. A setting for the method comes
with the second method.

## Later work in `dearest.rsvp-web`

1. The guest list gets a "Copy link" button for each party.
2. The `sites` server reads `invite` from the link, opens the site and keeps the
   party in a cookie.
3. The RSVP page uses the name search when there is no link.
