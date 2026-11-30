// `/`: the welcome flow until the game engine (the onboarding set, §8.3) is installed, the library
// after. If the core cannot list artifacts (an early core), the library.
import { redirect } from '@sveltejs/kit';
import { commands } from '#lib/bindings.ts';
import { engineReady } from '#lib/welcome.ts';

export async function load() {
  let target = '/library';
  try {
    const r = await commands.artifactsList();
    if (r.status === 'ok' && !engineReady(r.data)) target = '/welcome';
  } catch {
    // no answer: the library shows the core's error
  }
  redirect(307, target);
}
