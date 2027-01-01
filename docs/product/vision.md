# Product vision

Date: 2026-11-25

This document records the target state of Dearest. It is not a build plan.
Each feature gets its own design in `docs/superpowers/specs/`.

## What the product does

Dearest helps a couple set up their wedding and manage the outbound
communication to their guests. There are five steps in three groups. Each
step is optional. A couple does the steps that fit them.

**Your wedding**

- **Add your events.** The ceremony, the reception, the golf the day after.
  Each event has its own RSVP questions, such as meal choice and dietary
  needs.
- **Build your website.** Put the wedding details online, with a security
  level (see [Site security](#site-security)) and an address (see
  [Website address](#website-address)).

**Your guests**

- **Build your guest list.** Import guests, or collect contact details
  with a form. Choose which people are invited to which event. The RSVP
  replies show here, next to each person.

**Messages to your guests**

- **Send save the dates.** Tell guests the date early. No reply needed.
- **Send RSVP requests.** Ask guests to reply on the website for each
  event, and remind the ones who have not replied.

## Step dependencies

The steps are a graph, not a sequence. A couple can start at any step. An
arrow means "needs".

```mermaid
flowchart RL
    std[Send save the dates] --> guests[Build your guest list]
    requests[Send RSVP requests] --> events[Add your events]
    requests --> guests
    requests --> website[Build your website]
```

`Add your events`, `Build your website` and `Build your guest list` need
nothing. A couple can send save the dates before they finalise the events.

## Example paths

```mermaid
flowchart LR
    start([New wedding]) --> web[Build website]
    start --> import[Import guests]
    start --> collect[Collect contact details]
    collect --> sort[Sort replies into guest list]
    sort --> std
    import --> rsvp[Send RSVP requests]
    import --> std[Send save the dates]
    std -->|months later| rsvp
    web -.->|later| rest[Everything else]
```

- Put up a website first, then do the rest later.
- Import guests, then send RSVP requests.
- Import guests, send save the dates, then send RSVP requests months later.
- Collect contact details, send save the dates, then send RSVP requests.

## Core concepts

| Concept | Example | Today |
| --- | --- | --- |
| `weddings` | Will & Julia | Exists as `tenants` |
| `wedding_events` | The ceremony, the reception, the dinner the evening before, the golf the day after | Not built |
| `parties` | The Smith family | Not built |
| `party_members` | John Smith, Amanda Smith | Not built |
| `party_member_rsvp` | Whether one party member goes to one wedding event | Not built |

```mermaid
erDiagram
    weddings ||--o{ wedding_events : has
    weddings ||--o{ parties : invites
    parties ||--o{ party_members : contains
    party_members ||--o{ party_member_rsvp : gives
    wedding_events ||--o{ party_member_rsvp : receives
```

## Outbound channels

The product contacts guests and parties by:

- email
- WhatsApp

## Website address

Each wedding website has an address of the form `dearest.rsvp/to/<slug>`,
for example `dearest.rsvp/to/alex-and-sam`.

- The couple chooses the slug in the website setup.
- A slug is unique across all weddings.
- The app header shows the logo and `/to/<slug>` on every page, so a
  wedding planner with many weddings always sees which wedding is open.
- Until the couple chooses a slug, the app makes one from the wedding
  name: lower case, `&` becomes `and`, accents are removed and other
  characters become one `-`. The API does not store a slug yet.

## Site security

The couple picks one access level for the wedding website.

| Level | How it works |
| --- | --- |
| Open | Anyone with the address can see the site. |
| Password | One shared password opens the site. |

A personal invite link also opens the site, with no password.

## Guest identification

RSVP must know the party of the guest. There are two ways.

| Way | How it works |
| --- | --- |
| Personal invite link | Each party has its own link. The couple puts it in the message to that party. |
| Name search | A guest without a link types their full name on the website. |

This is for convenience. It is not proof of who the guest is. A later way of
identification can be added, and RSVP does not change.

See the [guest identification design](../superpowers/specs/2027-01-01-guest-identification-design.md).

## Auth for each step

| Step | Guest response | Auth |
| --- | --- | --- |
| Contact collection | Yes, a form | None. Anyone can submit. The couple sorts submissions into the guest list. |
| Save the dates | No | None |
| RSVP | Yes | A personal invite link, or the website access level and a name search. |

```mermaid
flowchart TD
    guest([Guest opens the website]) --> link{Personal link?}
    link -->|Yes| party[Party is known]
    link -->|No| level{Website access}
    level -->|Password| pw[Enter shared password] --> find[Type full name]
    level -->|Open| find
    find --> party
    party --> reply[RSVP for each event]
```
