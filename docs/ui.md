# UI: One Program, Two Targets

Status: design sketch. Nothing here is built. Syntax is provisional.

This is the frontend that `web-forms.md` deferred ("a UI is coming"). The client is written in Ouro, compiled to WebAssembly from the same program as the server, embedded in the server binary and served from it. It talks to the JSON API that `web-forms.md` defines. Nobody writes TypeScript, and nothing is generated into the repo.

The model is modern single-page apps (Leptos, Dioxus, React with Suspense), cut down and made opinionated: data loading, forms and styling are part of the framework instead of libraries you wire together.

## Goals

- **No glue.** No query client library, no form library, no generated API types, no CSS files. The declarations and records the server already has are the contract.
- **Data is never "maybe loading".** Every query suspends; component code always has its data.
- **No flashing back.** Once a section has shown data, refetches keep the old content up until the new data arrives.
- **Plain Ouro.** Components are functions. `if`, `match` and comprehensions work as usual; there are no special control-flow components.
- **The backend says what data is; the frontend decides how it looks.** No labels, icons or widgets on the server, except an action's display settings (`label`, `icon`, `confirm`, `priority`), which come from Phil's Python framework (`web-forms.md`, 2026-12-06).
- **Checked at compile time:** links, form layouts, action targets, styles, and what client code may import.

## Layout

```
chirp/
  posts.ouro, users.ouro, ...   # server: groups, listings, details, actions
  ui/
    app.ouro                    # client entry: the list of pages
    pages.ouro
    parts.ouro                  # shared components
```

The server serves the bundle with one argument:

```python
APP = Router(groups=[posts, users], ..., client=chirp.ui.app.CLIENT)
```

Every GET that isn't an API route returns the bundle. `ouro build` still produces one binary.

## The client/server split

The client starts at its own entry. It may import declarations (groups, listings, details, actions), records that implement `Json`, and client libraries. Importing `orm`, a DAO, `Session` or anything else server-only is a compile error at the import. The server can't import client modules, so the dependency only goes one way: deleting the frontend changes nothing on the backend.

## Calling the backend

From a client module, a declaration is a remote call. It takes only the request part; the server fills in dependencies like `session` and `me`.

| Server declaration | Client call | Returns |
|---|---|---|
| `detail posts` | `posts.detail(id)` | `PostSchema`, raises `PostNotFound` |
| `listing posts` | `posts.list(request)` | `Page[PostItemSchema]` |
| `listing posts.replies` | `posts.replies(RepliesQuery(post=id), request)` | `Page[PostItemSchema]` |
| `action posts.create` | `posts.create(NewPost(...))` | `PostCreated` |

The compiler builds these calls into the bundle using the same codecs as the server.

### Reads suspend

A detail or listing call returns its data directly. If the data isn't cached, the component suspends and the nearest boundary shows its fallback until it arrives. The editor marks calls that can suspend the same way it marks calls that can raise.

- **Every page is a boundary.** `boundary(child, fallback=...)` makes another one, so a section can load separately.
- **After a boundary has shown content, refetches are transitions.** The old content stays up, marked pending (dimmed), until the new data arrives. There's no code for this.
- **Errors.** Domain errors are typed with `raises` (a page can declare `raises PostNotFound`, and the router shows not-found). Network failures aren't typed per call; they go to the nearest boundary, which shows "couldn't load" with a retry.

### The query cache

Built in, not a library.

- **Keyed by the typed input:** `(declaration, request value)`. Values compare structurally, so there are no hand-written keys.
- **Dedupes** identical requests in flight.
- **Invalidates by model.** An action's response says which models it changed. Cached listings and details that read those models go stale and refetch (as transitions) if a mounted component uses them.
- **Drops** entries no mounted component has used for a while.

### Actions

Called from `action_form`, `action_button`, or an event handler. After one succeeds, the cache invalidates as above.

Details and list items carry which of the group's actions apply to each object, from `available=` and `disabled=` (the item `web-forms.md` deferred). `action_button` uses it: an unavailable action isn't shown, and a disabled one is greyed out with the server's reason.

## Pages

```python
from legacy_web.ui import page, Html, boundary, action_form, action_button, list_view, go
from chirp.posts import posts
from chirp.schemas import RepliesQuery
from chirp.ui.parts import shell, post_card

page home(path="/") -> Html:
    feed = posts.timeline()
    return shell("Home", [
        action_form(posts.create, submit="Post"),
        div(cls="flex flex-col gap-3", children=[post_card(p) for p in feed.items]),
    ])


page post(path="/posts/{id}", id: PostId) -> Html raises PostNotFound:
    p = posts.detail(id)
    return shell("Post", [
        text(p.text, cls="text-lg whitespace-pre-wrap"),
        row(cls="gap-2", children=[
            action_button(posts.like, p),
            action_button(posts.unlike, p),
            action_button(posts.delete, p, after=go(home)),
        ]),
        action_form(posts.reply, p, submit="Reply"),
        boundary(replies(p.id), fallback=text("Loading replies…")),
    ])


def replies(post: PostId) -> Html:
    found = posts.replies(RepliesQuery(post=post))
    return div(cls="flex flex-col gap-2", children=[post_card(r) for r in found.items])
```

- `page` is a library-defined form. Its parameters come from the URL path and query string, decoded with the `Json` and `Checked` codecs. A URL that doesn't decode is not found.
- Only one of like and unlike shows; delete shows only on your own posts, and is disabled with a reason when the post has replies.
- Navigation is client-side. `link(page, ...)` and `go(page, ...)` name a real page with its parameters, so a broken link is a compile error.

### List pages keep their state in the URL

```python
page explore(path="/explore", list: posts.Request = posts.Request()) -> Html:
    found = posts.list(list)
    return shell("Explore", [list_view(posts.list, list, found, row=post_card)])
```

`list_view` reads the listing's declaration and builds a search box (if it has `search=`), a control for each `filters=` column chosen by the column's type (the table in `web-forms.md`), a sort menu and a pager. Each change navigates to the same page with a new `list`: the URL updates, the query reruns, and the old results stay up until the new ones arrive. Back, refresh and sharing a link all work, and the page has no event handlers.

## Components

```python
def post_card(p: PostItemSchema) -> Html:
    open = state(False)
    return div(cls="flex flex-col gap-2 p-4 rounded-lg border hover:bg-gray-50", children=[
        row(cls="items-center gap-2", children=[
            link(user_page, id=p.author.id, text=f"@{p.author.handle}", cls="font-semibold"),
            text(ago(p.posted_at), cls="text-sm text-gray-500"),
        ]),
        text(p.text, cls="whitespace-pre-wrap"),
        row(cls="gap-4", children=[
            action_button(posts.like, p, label=f"♥ {p.likes}"),
            button(f"{p.replies} replies", on_click=fn() => open.set(not open.value)),
        ]),
        boundary(replies(p.id)) if open.value else empty(),
    ])
```

- **A component is a `def` that returns `Html`,** a typed tree. Text is always escaped, so there is no way to inject markup.
- **Rerun and diff.** When a component's props, the cached data it read, or its state change, it reruns and the runtime diffs its output against the last one. A child whose props are the same values as last time is skipped; values can't change, so this is always safe. There are no signals and no reactive graph: pages are small (a listing returns at most 200 rows), and this keeps `if` and comprehensions ordinary.
- **`state(initial)`** is a slot owned by one component instance: `.value` reads it, `.set(x)` replaces the value and reruns the component. The compiler gives each `state(...)` a fixed identity and rejects one inside an `if`, `match` arm, comprehension or lambda.

## Forms

A form comes from an action's input record.

```python
action_form(posts.create)
```

Each field gets a widget from its type:

| Field type | Widget |
|---|---|
| `str` | text input (a `Checked` maximum length sets `maxlength`) |
| `int`, `float` | number input |
| `bool` | checkbox |
| `Date`, `DateTime` | date picker |
| an enum | select, with options from its cases |
| `T \| None` | the widget for `T`, not required |
| an id (`UserId`) | searchable combobox over that group's listing, using its `search=` |
| a record | fieldset |
| `list[T]` | repeatable rows |

- Labels default from field names (`account_type` → "Account type"). For an action on an object, the form prefills from the object.
- **Validation runs the same `Checked` rules in the browser** as the server, compiled from the same code. Errors show as you type; the server checks again on submit and returns the same `ValidationError`, mapped to fields by path. Errors the action raises show at the top of the form.
- Submit shows a pending state, invalidates the cache on success, then clears the form or closes its dialog.

A custom layout names fields by reference, not string path:

```python
action_form(roles.update, role, layout=[
    field(RoleInput.name),
    grid([field(RoleInput.levels, key=r) for r in Resource.cases()]),
])
```

Naming a field the record doesn't have is a compile error, and so is leaving out a required field without a default.

When a field needs a different widget, give the data a meaningful type (`record Body(str)`) and map that type to a widget in the client. Don't put widget hints on the server.

## Styles

Tailwind's class names, checked by the compiler. There are no CSS files.

```python
div(cls="flex flex-col gap-2 p-4 rounded-lg border hover:bg-gray-50")
```

- **`cls` takes string literals.** The compiler parses each class. An unknown class is a compile error with a suggestion (`flx` → did you mean `flex`).
- **Conflicts resolve in order.** The compiler knows which property each class sets, so in `"p-2 p-4"` the later class wins regardless of CSS order. A duplicate in one literal is a warning.
- **Conditionals are expressions:** `cls="text-red-600" if overdue else "text-gray-900"`. Building a class name from pieces (`"bg-" + color`) is a compile error.
- **The compiler generates the CSS.** It knows every literal in the program, emits one rule per class used, and embeds the stylesheet in the bundle.
- **The theme** (colours, spacing scale, fonts, breakpoints) is an Ouro record.
- **Ouro's own engine, a subset first:** layout, flex and grid, spacing, sizing, colour, typography, borders, radius, shadows, and the variants `hover:`, `focus:`, `disabled:`, `sm:`/`md:`/`lg:` and `dark:`. It grows as real pages need more.

Built-in components (`row`, `button`, `card`, `dialog`, the form widgets, `list_view`) are written with the same utilities and take an extra `cls`, applied last.

## The client entry

```python
from legacy_web.ui import Client
from chirp.ui.pages import home, explore, post, user_page

CLIENT = Client(pages=[home, explore, post, user_page])
```

## Runtime

- `ouro_rt` splits into a shared core, a server part (HTTP, SQLite) and a web part (diffing, events, routing, the query cache, fetch). The web part builds for `wasm32`.
- WASM can't touch the page directly, so a small hand-written JS file passes calls through: create an element, set an attribute, listen for an event, fetch, read and write the URL. Users never see it.
- No server-side rendering. The page is blank until the bundle loads, then fetches its data. That suits internal tools.

## Compile-time checks

- Client code imports `orm`, a DAO, `Session` or another server-only module.
- A declaration is called with the wrong request type.
- A link or `go` names a page with missing or wrongly typed parameters.
- `action_button(posts.like, u)` where `u` isn't one of the group's objects.
- A form layout names a field the input record doesn't have, or leaves out a required one.
- `state(...)` inside a conditional, comprehension or lambda.
- An unknown Tailwind class, or a class built from pieces.

## Deferred

- **Server-side rendering,** hydration and streaming.
- **Push** (a websocket so the server can tell the client data changed). Refetch on action and on page visit first.
- **Infinite scroll.** The pager first.
- **Naming a listing's columns in client code,** for sorting or filtering by hand (`posts.columns.posted_at.desc`?). `list_view` covers the common case.
- **Optimistic updates.** Actions wait for the server.
- **WASM widgets with rich local behaviour** (drag and drop, canvas).
- **Exploratory direction, not planned:** screens built at runtime as data, a shipped component library, LLM-proposed screens and a bandit choosing between them.

## Assumed language additions

- Everything `web-forms.md`, `json.md` and `serve.md` assume, including library-defined forms (`page` is one more).
- A WASM build target.
- The compiler can inspect a record's fields and their types when it compiles a library (forms, `list_view`). `json.md`'s codecs need the same thing; it should be one feature.
- Conditional expressions (`a if c else b`) and lambdas (`fn() => ...`), as used above.

## Alternatives considered

- **Server-driven UI** (the server sends a tree of components each time, LiveView-style patches). Rejected for now as too dynamic; kept as the exploratory direction.
- **Server-rendered pages with full page loads.** Rejected: full page loads are not acceptable.
- **The Elm model** (`Msg` enum, `update` returning the model and commands). Rejected for the boilerplate of every change going through one `update`.
- **Leptos-style signals** (components run once, fine-grained updates). Rejected: with suspense and transitions required, components are plain functions of their data, and rerunning them with a diff is enough at this scale. Signals would need special `Show`/`For` forms instead of `if` and comprehensions.
- **Generating a TypeScript client** (OpenAPI to orval, generated form registries). That is the glue this design removes.
- **Bundling Tailwind's CLI** to generate CSS. Full coverage at once, but a large external binary; `ouro_rt` stays dependency-light.
- **Typed style functions** (`style=[flex, gap(2)]`). Rejected for Tailwind's names, which people and LLMs already know.
