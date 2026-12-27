# Accessibility

The dashboard targets **WCAG 2.1 level AA**.

## How it is checked

`web/e2e/yz-accessibility.spec.ts` signs in and runs axe (tags `wcag2a`, `wcag2aa`, `wcag21a`,
`wcag21aa`) on every page, in the light color scheme and again in the dark one. By then the earlier
specs have filled the pages with real data: adoption, versions, schema impact and rollouts. The
pages checked are:

- the overview, a project and an application;
- an environment's consumers, versions, publish, tokens, promotion and rollouts tabs, with an open
  rollout and with an ended one;
- audit, account, users, and the page-not-found page.

The workflow specs also run axe on the pages they visit, and they drive the tabs with the keyboard
(arrow keys). Every check runs in CI on every push. A violation fails the build.

## What the dashboard does

- **Keyboard**: everything works without a mouse. Tabs follow the ARIA tabs pattern, with arrow
  keys moving between them. A skip link goes to the main content. Focus is always visible
  (`:focus-visible` outline).
- **Color**: the light and dark themes follow the system setting, and both meet AA contrast. An
  adoption state is never shown by color alone: each badge carries its name ("Confirmed", "Stale").
  The adoption bar has a text equivalent.
- **Announcements**: validation results and schema impact are live regions (`aria-live="polite"`).
  Errors use `role="alert"` and confirmations use `role="status"`.
- **Forms**: every input has a label, and errors are shown in text next to the action.

## Limits

axe finds about half of WCAG problems. Nobody has tested the dashboard with a screen reader user.
Reports are welcome as issues labeled `accessibility`.
