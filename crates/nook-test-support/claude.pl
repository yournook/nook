# Stands in for Claude Code, see `FakeClaude` in src/claude.rs. What it does with hooks is
# what docs/agent-behavior.md describes in 1.1 to 1.4.
use strict;
use warnings;
use Cwd qw(getcwd);
use JSON::PP;

my ($dir, @args) = @ARGV;
my $json = JSON::PP->new->utf8->canonical;

sub slurp {
    my ($path) = @_;
    open my $file, '<', $path or die "$path: $!";
    local $/;
    return scalar <$file> // '';
}

# The file gets its name once it is whole, because a test may read it at any moment.
sub spew {
    my ($path, $value) = @_;
    open my $file, '>', "$path.$$" or die "$path: $!";
    print $file $json->encode($value);
    close $file or die "$path: $!";
    rename "$path.$$", $path or die "$path: $!";
}

# Only the last --settings counts.
my $settings = '{}';
while (@args) {
    my $arg = shift @args;
    last if $arg eq '--';
    $settings = shift @args if $arg eq '--settings';
}
$settings = slurp($settings) unless $settings =~ /^\s*\{/;
my $groups = $json->decode($settings)->{hooks}{PreToolUse} // [];

# Why the hook blocks the operation, or nothing.
sub refusal {
    my ($hook) = @_;
    my $script = "$hook->{command}\n";
    my $status = system '/bin/sh', '-c', "{ $script} < \"\$0\" 2> \"\$1\"",
        "$dir/input.json", "$dir/stderr";
    return slurp("$dir/stderr") if $status >> 8 == 2;
    return 'failed; blocking because onFailure is "block"'
        if $status != 0 && ($hook->{onFailure} // '') eq 'block';
    return;
}

my @results;
for my $call (@{ $json->decode(slurp("$dir/calls.json")) }) {
    my ($tool, $input) = @$call;
    spew("$dir/input.json", {
        session_id => 'fake',
        hook_event_name => 'PreToolUse',
        cwd => getcwd(),
        tool_name => $tool,
        tool_input => $input,
    });
    my @hooks = map { @{ $_->{hooks} } }
        grep { my $only = $_->{matcher} // '*'; $only eq '*' || $tool =~ /^(?:$only)$/ } @$groups;
    my ($refusal) = map { refusal($_) } @hooks;
    system '/bin/sh', '-c', $input->{command} if $tool eq 'Bash' && !defined $refusal;
    push @results, [$tool, $refusal];
}
spew("$dir/results.json", \@results);
