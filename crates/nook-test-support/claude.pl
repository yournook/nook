# Stands in for Claude Code, see `Cli::ClaudeCode` in src/cli.rs. What it does with hooks is
# what docs/agent-behavior.md describes in 1.1 to 1.4, and with its conversations in 1.6.
use strict;
use warnings;
use Cwd qw(getcwd);
use JSON::PP;

my ($dir, @args) = @ARGV;

# The home that keeps its login. Without the variable, it uses the one that it finds by itself.
my $home = $ENV{CLAUDE_CONFIG_DIR} // 'default';
sub note {
    my ($name, $line) = @_;
    open my $file, '>>', "$dir/$name" or die "$dir/$name: $!";
    print $file "$line\n";
    close $file or die "$dir/$name: $!";
}
if (($args[0] // '') eq 'auth') {
    die "it would change the login of the user\n" if $home eq 'default';
    my $login = "$home/.credentials.json";
    if ($args[1] eq 'logout') {
        note('signed-out', $home);
        exit 1 if -e "$dir/cannot-sign-out";
        unlink $login;
        exit 0;
    }
    $| = 1;
    print "Visit https://example.com/login?code=secret-code\nPaste code here > ";
    my $code = <STDIN> // '';
    print "secret-answer\n";
    # It can have stored something before it fails.
    open my $file, '>', $login or die "$login: $!";
    print $file 'secret-login';
    close $file or die "$login: $!";
    exit($code =~ /^yes/ ? 0 : 1);
}
note(grep({ $_ eq '/usage' } @args) ? 'asked-homes' : 'homes', $home);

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

# Only the last --settings counts, and what is no option is the prompt.
my %options = ('--settings' => '{}');
my $said;
while (@args) {
    my $arg = shift @args;
    if ($arg eq '--') {
        $said = $args[-1] if @args;
        last;
    }
    if ($arg =~ /^--(?:settings|session-id|resume)$/) {
        $options{$arg} = shift @args;
    } elsif ($arg !~ /^-/) {
        $said = $arg;
    }
}

# It remembers a conversation by its ID, as 1.6 describes.
my $resumed = $options{'--resume'};
my $session = $resumed // $options{'--session-id'} // 'fake';
my $transcript = "$dir/conversation-$session.jsonl";
sub record {
    my ($text) = @_;
    open my $file, '>>', $transcript or die "$transcript: $!";
    print $file $text;
    close $file or die "$transcript: $!";
}
if (defined $resumed && (!-s $transcript || -e "$dir/forgets")) {
    print STDERR "No conversation found with session ID: $resumed\n";
    exit 1;
}
if (!defined $resumed && defined $options{'--session-id'} && -e $transcript) {
    print STDERR "Error: Session ID $session is already in use.\n";
    exit 1;
}
# A conversation belongs to the account in which it began.
my $account = "$dir/account-$session";
if (defined $resumed && -e $account && slurp($account) ne "$home\n") {
    print STDERR "Failed to resume session: This session was started with another account\n";
    exit 1;
}
note("account-$session", $home) unless -e $account;
if (-e "$dir/refuses") {
    unlink "$dir/refuses" or die "$dir/refuses: $!";
    print STDERR "Not logged in\n";
    exit 1;
}

my $settings = $options{'--settings'};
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
        session_id => $session,
        hook_event_name => $event,
        cwd => getcwd(),
        transcript_path => $transcript,
        %input,
    });
    my $tool = $input{tool_name} // '';
    my @hooks = map { @{ $_->{hooks} } }
        grep { my $only = $_->{matcher} // '*'; $only eq '*' || $tool =~ /^(?:$only)$/ }
        @{ $groups->{$event} // [] };
    my ($refusal) = map { refusal($_) } @hooks;
    return $refusal;
}

run_hooks('SessionStart', source => defined $resumed ? 'resume' : 'startup');
record($json->encode({ type => 'user', message => { content => $said } }) . "\n")
    if defined $said;
my @lines = -e $transcript ? split /\n/, slurp($transcript) : ();
my @said = map { $_->{message}{content} }
    grep { ref $_ eq 'HASH' && ($_->{type} // '') eq 'user' }
    map { eval { $json->decode($_) } // () } @lines;
spew("$dir/remembered.json", \@said);
my @results;
sub make_calls {
    for my $call (@_) {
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
}

# Why a hook does not let the agent end, or nothing. It says so with code 2 and its standard
# error, or with code 0 and JSON. Every other failure lets the agent end.
sub reason_to_go_on {
    my ($hook, $is_again, $message) = @_;
    spew("$dir/stop.json", {
        defined $message ? (last_assistant_message => $message) : (),
        session_id => $session,
        hook_event_name => 'Stop',
        cwd => getcwd(),
        transcript_path => $transcript,
        stop_hook_active => $is_again ? JSON::PP::true : JSON::PP::false,
    });
    my $status = system '/bin/sh', '-c',
        "{ $hook->{command}\n} < \"\$0\" > \"\$1\" 2> \"\$2\"",
        "$dir/stop.json", "$dir/stop.stdout", "$dir/stop.stderr";
    return slurp("$dir/stop.stderr") if $status >> 8 == 2;
    return if $status != 0;
    my $answer = eval { $json->decode(slurp("$dir/stop.stdout")) } // {};
    return ($answer->{decision} // '') eq 'block' ? $answer->{reason} : undef;
}

make_calls(@{ $json->decode(slurp("$dir/calls.json")) });
# After an error, another event comes in place of this one.
unless (-e "$dir/failure") {
    my @goes_on = -e "$dir/goes-on.json" ? @{ $json->decode(slurp("$dir/goes-on.json")) } : ();
    my @messages = -e "$dir/messages.json" ? @{ $json->decode(slurp("$dir/messages.json")) } : ();
    my @hooks = map { @{ $_->{hooks} } } @{ $groups->{Stop} // [] };
    my @sent_back;
    spew("$dir/sent-back.json", \@sent_back);
    # The limit is only for a test that would not end.
    while (@sent_back < 10) {
        my ($reason) = grep { defined }
            map { reason_to_go_on($_, scalar @sent_back, $messages[@sent_back]) } @hooks;
        last unless defined $reason;
        push @sent_back, $reason;
        spew("$dir/sent-back.json", \@sent_back);
        make_calls(@{ shift @goes_on // [] });
    }
    # As with `--print`, which prints only the message with which it ends.
    if (defined(my $last = $messages[@sent_back])) {
        utf8::encode($last);
        print "$last\n";
    }
}
spew("$dir/results.json", \@results);
if (-e "$dir/failure") {
    record(slurp("$dir/transcript.jsonl"));
    print slurp("$dir/failure");
    exit 1;
}
