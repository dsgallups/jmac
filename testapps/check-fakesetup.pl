#!/usr/bin/perl
# check-fakesetup.pl INSTALLER SETUP_ID_BIN PAYLOAD_EXE LINKED_IMAGE
#
# The Makefile runs this on every fakesetup build (WP-4.4a), before the installer lands in bin/:
# the layout WP-4.7's Inno detector and fakesetup's own overlay reader rely on must hold, or the
# build fails. It checks that
#   1. the installer starts with the linked program, byte for byte;
#   2. the linked program has nothing after its last section's raw data (no COFF symbol table or
#      other trailer), so the overlay starts where that section ends: the offset fakesetup.c's
#      overlay_start() computes;
#   3. the overlay starts with the 64-byte setup ID file, which starts with Inno's
#      "Inno Setup Setup Data (";
#   4. the rest of the installer is the payload, byte for byte, and starts with "MZ";
#   5. the linked program carries Inno's version comment "This installation was built with Inno
#      Setup." in UTF-16LE (the version resource, src/fakesetup.rc).
# Prints one `check-fakesetup: <installer> ok (...)` line, or names what is wrong and exits 1.
use strict;
use warnings;

sub slurp {
    my ($path) = @_;
    open(my $fh, '<:raw', $path) or die "check-fakesetup: cannot read $path: $!\n";
    local $/;
    my $data = <$fh>;
    close($fh);
    return defined $data ? $data : '';
}

sub bad {
    print STDERR "check-fakesetup: $_[0]\n";
    exit 1;
}

@ARGV == 4 or bad('usage: check-fakesetup.pl INSTALLER SETUP_ID_BIN PAYLOAD_EXE LINKED_IMAGE');
my ($installer_path, $id_path, $payload_path, $image_path) = @ARGV;
my $installer = slurp($installer_path);
my $id = slurp($id_path);
my $payload = slurp($payload_path);
my $image = slurp($image_path);

# The end of the last section's raw data, read as fakesetup.c's overlay_start() reads it.
sub overlay_start {
    my ($b) = @_;
    return 0 if length($b) < 0x40 || substr($b, 0, 2) ne 'MZ';
    my $pe = unpack('V', substr($b, 0x3c, 4));
    return 0 if $pe + 24 > length($b) || substr($b, $pe, 4) ne "PE\0\0";
    my $n = unpack('v', substr($b, $pe + 6, 2));
    my $opt = unpack('v', substr($b, $pe + 20, 2));
    my $sec = $pe + 24 + $opt;
    return 0 if $sec + $n * 40 > length($b);
    my $end = 0;
    for my $i (0 .. $n - 1) {
        my ($size, $ptr) = unpack('VV', substr($b, $sec + $i * 40 + 16, 8));
        $end = $ptr + $size if $size && $ptr + $size > $end;
    }
    return $end;
}

my $len = length($image);
my $overlay = overlay_start($image);
$overlay or bad("$image_path is not a PE image with sections");
$overlay == $len
    or bad("$image_path: its last section ends at $overlay but the file is $len bytes "
        . '(a trailer after the sections would hide the setup ID from overlay_start)');
substr($installer, 0, $len) eq $image or bad("$installer_path does not start with $image_path");
overlay_start($installer) == $overlay or bad("$installer_path: the overlay is not at $overlay");
length($id) == 64 or bad("$id_path is " . length($id) . ' bytes, not 64');
substr($id, 0, 23) eq 'Inno Setup Setup Data (' or bad("$id_path does not start with Inno's setup ID");
substr($installer, $overlay, 64) eq $id or bad("$installer_path: no setup ID at the overlay ($overlay)");
my $rest = substr($installer, $overlay + 64);
substr($payload, 0, 2) eq 'MZ' or bad("$payload_path is not a PE image");
$rest eq $payload or bad("$installer_path: what follows the setup ID is not $payload_path");
my $comment = 'This installation was built with Inno Setup.';
(my $utf16 = $comment) =~ s/(.)/$1\0/gs;
index($image, $utf16) >= 0 or bad("$image_path has no UTF-16 \"$comment\" (src/fakesetup.rc)");
printf "check-fakesetup: %s ok (setup ID at %d, payload %d bytes)\n", $installer_path, $overlay,
    length($payload);
exit 0;
