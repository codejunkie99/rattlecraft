#!/usr/bin/perl
# Writes unicode_tables.rs from the Unicode Character Database that Perl contains.
# Run it from this directory: perl unicode_tables.pl > unicode_tables.rs
#
# A run table is a string: one symbol for the value of the property, then the number of code
# points in decimal digits when the run has more than one code point. The runs start at U+0000.
use strict;
use warnings;
use Unicode::UCD qw(prop_invmap);

my @SYM = ('A' .. 'Z', 'a' .. 'z', split(//, '!#$%&*+,-./:;<=>?@^_|~'));

sub prop {
    my ($name) = @_;
    my ($l, $m, $f, $d) = prop_invmap($name);
    return ($l, $m);
}

# Gives the value of a property for each run, as a list of [first, last, value].
sub runs {
    my ($name) = @_;
    my ($l, $m) = prop($name);
    my @r;
    for my $i (0 .. $#$l) {
        my $end = $i < $#$l ? $l->[ $i + 1 ] - 1 : 0x10FFFF;
        push @r, [ $l->[$i], $end, $m->[$i] ];
    }
    return \@r;
}

# Splits two run lists at each boundary of either list and calls $f->(first, last, a, b).
sub zip2 {
    my ($a, $b, $f) = @_;
    my ($i, $j, $c) = (0, 0, 0);
    while ($c <= 0x10FFFF) {
        my $e = $a->[$i][1] < $b->[$j][1] ? $a->[$i][1] : $b->[$j][1];
        $f->($c, $e, $a->[$i][2], $b->[$j][2]);
        $i++ if $a->[$i][1] == $e;
        $j++ if $b->[$j][1] == $e;
        $c = $e + 1;
    }
}

sub merge {
    my ($r) = @_;
    my @out;
    for my $x (@$r) {
        if (@out && $out[-1][2] eq $x->[2]) { $out[-1][1] = $x->[1]; }
        else                                { push @out, [@$x]; }
    }
    return \@out;
}

sub text {
    my ($name, $doc, $s) = @_;
    print "\n/// $doc\npub const $name: &str = \"";
    my $w = 110;
    if (length($s) <= $w) { print "$s\";\n"; return; }
    print "\\\n";
    while (length $s) {
        my $n = length($s) > $w ? $w : length $s;
        # A line of a Rust string must not start with a space after a continuation.
        $n-- while $n < length($s) && substr($s, $n, 1) eq ' ';
        print "    ", substr($s, 0, $n);
        $s = substr($s, $n);
        print length $s ? "\\\n" : "\";\n";
    }
}

sub table {
    my ($name, $doc, $r, $map) = @_;
    my $s = '';
    for my $x (@{ merge($r) }) {
        my $sym = $map->{ $x->[2] };
        die "$name: no symbol for $x->[2]" unless defined $sym;
        my $n = $x->[1] - $x->[0] + 1;
        $s .= $sym . ($n > 1 ? $n : '');
    }
    text($name, $doc, $s);
}

my $version = Unicode::UCD::UnicodeVersion();
print "//! Generated from the Unicode Character Database $version by `unicode_tables.pl`. Do not edit.\n";
print "//!\n//! Copyright (C) 1991-2022 Unicode, Inc. The data files are under the Unicode License v3\n";
print "//! (https://www.unicode.org/license.txt).\n";

my $gc = runs('General_Category');

# Line breaking. Hangul syllables are one run: the code computes H2 and H3. Quotation marks are
# split by general category, and brackets by East Asian width.
{
    my @names = qw(XX AI AL B2 BA BB BK CB CJ CL CM CP CR EB EM EX GL HL HY ID IN IS JL JT JV LF NL NS NU OP
        PO PR QU RI SA SG SP SY WJ ZW ZWJ QUi QUf OPw CPw SAm H);
    my %m; @m{@names} = @SYM[ 0 .. $#names ];
    my @r;
    my $eaw = runs('East_Asian_Width');
    my @x;
    zip2(runs('Line_Break'), $gc, sub {
        my ($a, $b, $lb, $g) = @_;
        $lb = 'H' if $lb eq 'H2' || $lb eq 'H3';
        $lb = 'QUi' if $lb eq 'QU' && $g eq 'Pi';
        $lb = 'QUf' if $lb eq 'QU' && $g eq 'Pf';
        $lb = 'SAm' if $lb eq 'SA' && ($g eq 'Mn' || $g eq 'Mc');
        push @x, [ $a, $b, $lb ];
    });
    zip2(\@x, $eaw, sub {
        my ($a, $b, $lb, $w) = @_;
        $lb .= 'w' if ($lb eq 'OP' || $lb eq 'CP') && $w =~ /^[FWH]$/;
        push @r, [ $a, $b, $lb ];
    });
    print "\n/// Names of the line break classes, in the order of the symbols in [`LINE_BREAK`].\n";
    print "#[cfg(test)]\npub const LINE_BREAK_NAMES: &str = \"@names\";\n";
    table('LINE_BREAK', 'Line break class (UAX 14).', \@r, \%m);
}

# Bidirectional class.
{
    my @names = qw(L R AL EN ES ET AN CS NSM BN B S WS ON LRE LRO RLE RLO PDF LRI RLI FSI PDI);
    my %m; @m{@names} = @SYM[ 0 .. $#names ];
    print "\n/// Names of the bidirectional classes, in the order of the symbols in [`BIDI`].\n";
    print "#[cfg(test)]\npub const BIDI_NAMES: &str = \"@names\";\n";
    table('BIDI', 'Bidirectional class (UAX 9).', runs('Bidi_Class'), \%m);
}

# Grapheme clusters. The code computes LV and LVT.
{
    my %m = (Other => 'A', CR => 'B', LF => 'C', Control => 'D', Extend => 'E', ZWJ => 'F', Regional_Indicator => 'G',
        Prepend => 'H', SpacingMark => 'I', L => 'J', V => 'K', T => 'L', LV => 'M', LVT => 'M', ExtPict_XX => 'N');
    my @r = map { [ $_->[0], $_->[1], $_->[2] eq 'LVT' ? 'LV' : $_->[2] ] } @{ runs('Grapheme_Cluster_Break') };
    table('GRAPHEME', 'Grapheme cluster class (UAX 29), and extended pictographic characters.', \@r, \%m);
}

# Scripts, with two symbols for each value.
{
    my $r = runs('Script');
    my %n;
    $n{ $_->[2] } += $_->[1] - $_->[0] + 1 for @$r;
    delete @n{qw(Common Inherited Unknown)};
    my @names = (qw(Common Inherited Unknown), sort keys %n);
    my %m;
    $m{ $names[$_] } = $SYM[ int($_ / 52) ] . $SYM[ $_ % 52 ] for 0 .. $#names;
    my %code = map { my ($s) = Unicode::UCD::prop_value_aliases('Script', $_); $_ => $s } @names;
    text('SCRIPT_NAMES', 'ISO 15924 codes of the scripts, in the order of the symbols in [`SCRIPT`].', join(' ', map { $code{$_} } @names));
    text('SCRIPT_LABELS', 'Names of the scripts, in the same order.', join(' ', @names));
    my $s = '';
    for my $x (@{ merge($r) }) { my $k = $x->[1] - $x->[0] + 1; $s .= $m{ $x->[2] } . ($k > 1 ? $k : ''); }
    text('SCRIPT', 'Script (UAX 24). Each value has two symbols.', $s);
}

table('JOINING', 'Joining type of cursive scripts.', runs('Joining_Type'),
    { U => 'A', R => 'B', L => 'C', D => 'D', C => 'E', T => 'F' });

table('VERTICAL', 'Vertical orientation (UAX 50): A rotated, B upright, C transformed or rotated, D transformed or upright.',
    [ map { [ $_->[0], $_->[1], $_->[2] eq 'Rotated' ? 'R' : $_->[2] ] } @{ runs('Vertical_Orientation') } ],
    { R => 'A', Upright => 'B', Transformed_Rotated => 'C', Transformed_Upright => 'D' });

{
    my %k = (Mn => 'B', Me => 'B', Mc => 'C', Cf => 'D', map({ $_ => 'E' } qw(Pc Pd Ps Pe Pi Pf Po)), map({ $_ => 'F' } qw(Sc Sk Sm So)));
    my @r = map { [ $_->[0], $_->[1], $k{ $_->[2] } // 'A' ] } @$gc;
    table('CATEGORY', 'General category: B nonspacing or enclosing mark, C spacing mark, D format, E punctuation, F symbol, A other.',
        \@r, { map { $_ => $_ } 'A' .. 'F' });
}

{
    my $r = runs('Canonical_Combining_Class');
    my %v; $v{ $_->[2] } = 1 for @$r;
    my @v = sort { $a <=> $b } keys %v;
    my %m; @m{@v} = @SYM[ 0 .. $#v ];
    print "\n/// Values of the canonical combining class, in the order of the symbols in [`COMBINING`].\n";
    print "pub const COMBINING_VALUES: &[u8] = &[", join(', ', @v), "];\n";
    table('COMBINING', 'Canonical combining class.', $r, \%m);
}

sub b36 {
    my ($n) = @_;
    my $s = '';
    my $neg = $n < 0; $n = -$n if $neg;
    do { my $d = $n % 36; $s = ($d < 10 ? $d : chr(87 + $d)) . $s; $n = int($n / 36); } while $n;
    return ($neg ? '-' : '') . $s;
}

# Canonical decompositions of one step, without Hangul syllables and CJK compatibility ideographs.
{
    my ($l, $m, $f, $d) = prop_invmap('Decomposition_Mapping');
    my ($xl, $xm) = prop('Full_Composition_Exclusion');
    my $excluded = sub {
        my ($c) = @_;
        my ($lo, $hi) = (0, $#$xl);
        while ($lo < $hi) { my $k = int(($lo + $hi + 1) / 2); if ($xl->[$k] <= $c) { $lo = $k } else { $hi = $k - 1 } }
        return $xm->[$lo] eq 'Y';
    };
    open my $fh, '<', (grep { -e } map { "$_/unicore/Decomposition.pl" } @INC)[0] or die;
    my (@s, @arabic, $prev);
    $prev = 0;
    while (<$fh>) {
        next unless /^([0-9A-F]+)\t([0-9A-F]*)\t(.*)$/;
        my ($a, $b, $v) = (hex $1, length $2 ? hex $2 : hex $1, $3);
        if ($v !~ /^</) {
            next if $a >= 0xF900 && $a <= 0xFAFF || $a >= 0x2F800;
            die unless $a == $b;
            my @p = map { hex } split / /, $v;
            push @s, b36($a - $prev) . ($excluded->($a) ? '!' : ' ') . b36($p[0]) . (@p > 1 ? ' ' . b36($p[1]) : ' 0');
            $prev = $a;
        } elsif ($v =~ /^<(isolated|final|initial|medial)> (06[0-9A-F ]+)$/ && $a >= 0xFB50) {
            my ($form, @p) = (substr($1, 0, 2), map { hex } split / /, $2);
            push @arabic, [ $a, $form, @p ] if @p == 1 || (@p == 2 && $p[0] == 0x644 && $p[1] =~ /^(1570|1571|1573|1575)$/);
        }
    }
    text('DECOMPOSITION', 'Canonical decompositions: difference to the previous character, first part, second part or 0, in base 36. '
        . '`!` after the difference marks a character that composition does not produce.', join(',', @s));
    my %form = (is => 0, fi => 1, in => 2, me => 3);
    my @a = map { b36($_->[0]) . ' ' . $form{ $_->[1] } . ' ' . b36($_->[2]) . (@$_ > 3 ? ' ' . b36($_->[3]) : '') } sort { $a->[0] <=> $b->[0] } @arabic;
    text('ARABIC_FORMS', 'Arabic presentation forms: character, form (0 isolated, 1 final, 2 initial, 3 medial), letter, and alef of a ligature.', join(',', @a));
}

# Mirrored characters and paired brackets. Each pair appears one time, at its lower character.
{
    my $pairs = sub {
        my ($name, $keep) = @_;
        my ($l, $m) = prop($name);
        my %t;
        for my $i (0 .. $#$l) { $t{ $l->[$i] } = $m->[$i] if $m->[$i] =~ /^[0-9]+$/; }
        my ($p, @s) = (0);
        for my $c (sort { $a <=> $b } keys %t) {
            die "$name is not symmetric" unless $t{ $t{$c} } == $c;
            next unless $keep->($c, $t{$c});
            push @s, b36($c - $p) . ' ' . b36($t{$c} - $c);
            $p = $c;
        }
        return join(',', @s);
    };
    text('MIRROR', 'Mirrored characters: difference to the previous character, difference to the mirrored character, in base 36.',
        $pairs->('Bidi_Mirroring_Glyph', sub { $_[0] < $_[1] }));
    my %type;
    $type{ $_->[0] } = $_->[2] for @{ runs('Bidi_Paired_Bracket_Type') };
    text('BRACKETS', 'Opening brackets: difference to the previous bracket, difference to the closing bracket, in base 36.',
        $pairs->('Bidi_Paired_Bracket', sub { lc $type{ $_[0] } eq 'o' }));
}
