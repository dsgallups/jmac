/*
 * jmac's Rosetta helper (WP-4.5.2, G5; CCR-1.9-2). Built for x86_64 only and placed at
 * jmac.app/Contents/Helpers/jmac-rosetta.app by app/scripts/build-rosetta-helper.mjs.
 *
 * It does nothing and exits 0 at once. Its only job is to be an Intel-only app: when jmac
 * opens it through LaunchServices on a Mac without Rosetta, macOS shows its own "install Rosetta"
 * dialog and Apple's licence, which the user answers. jmac never installs Rosetta itself and
 * never agrees to the licence. The doctor's Rosetta probe also runs this program
 * (wtm_diag::rosetta::candidates): it starting at all means Rosetta works.
 *
 * SPDX-License-Identifier: GPL-3.0-or-later
 */
int main(void) {
    return 0;
}
