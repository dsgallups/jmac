// Deliberate render errors for the `ui` suite's error-handling checks. Both stay off unless the
// self-test arms them.
// - `route`: `/selftest/boom` throws while rendering; SvelteKit's per-route boundary shows the
//   root `+error.svelte` (our ErrorScreen).
// - `layout`: BoomProbe inside the root layout throws; the layout's RootBoundary shows ErrorScreen.
class Boom {
  route = $state(false);
  layout = $state(false);
}

export const boom = new Boom();

/** Throws (used from a template expression, so the throw happens during rendering). */
export function explode(where: string): never {
  throw new Error(`selftest: deliberate render error (${where})`);
}
