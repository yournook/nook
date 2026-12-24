# Stands in for Claude Code, see `Cli::ClaudeCode` in src/cli.rs. What it does with hooks is
# what docs/agent-behavior.md describes in 1.1 to 1.4.
use strict;
use warnings;
use Cwd qw(getcwd);
use JSON::PP;

my ($dir, @args) = @ARGV;
# The board asks it for the usage while it also runs for a task. It knows none, and must not
# make the calls of the task a second time.
exit 1 if grep { $_ eq '/usage' } @args;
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
$settings = $json->decode($settings);
my $groups = $settings->{disableAllHooks} ? {} : $settings->{hooks} // {};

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

# Runs the hooks of the event with this input, and returns why the first one blocks, if one
# does.
sub run_hooks {
    my ($event, %input) = @_;
    spew("$dir/input.json", {
        session_id => 'fake',
        hook_event_name => $event,
        cwd => getcwd(),
        transcript_path => "$dir/transcript.jsonl",
        %input,
    });
    my $tool = $input{tool_name} // '';
    my @hooks = map { @{ $_->{hooks} } }
        grep { my $only = $_->{matcher} // '*'; $only eq '*' || $tool =~ /^(?:$only)$/ }
        @{ $groups->{$event} // [] };
    my ($refusal) = map { refusal($_) } @hooks;
    return $refusal;
}

run_hooks('SessionStart', source => 'startup');
my @results;
for my $call (@{ $json->decode(slurp("$dir/calls.json")) }) {
    my ($tool, $input) = @$call;
    my %call = (
        tool_name => $tool,
        tool_input => $input,
        tool_use_id => 'call-' . (@results + 1),
    );
    my $refusal = run_hooks('PreToolUse', %call);
    push @results, [$tool, $refusal];
    next if defined $refusal;
    my $status = $tool eq 'Bash' ? system('/bin/sh', '-c', $input->{command}) : 0;
    if ($status == 0) {
        run_hooks('PostToolUse', %call, tool_response => 'what the tool printed');
    } else {
        run_hooks('PostToolUseFailure', %call, error => 'what the tool printed');
    }
}
spew("$dir/results.json", \@results);
if (-e "$dir/failure") {
    print slurp("$dir/failure");
    exit 1;
}
