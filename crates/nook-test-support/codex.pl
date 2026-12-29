# Stands in for Codex, see `Cli::Codex` in src/cli.rs. What it does with hooks is what
# docs/agent-behavior.md describes in 2.1 to 2.5, and with its conversations in 2.6. It works out the hash of a hook by itself, so
# that a hook with a wrong one is skipped as Codex would do.
#
# `codex.pl <dir> trust` trusts the hooks in the configuration of the user, as they can do on
# the first screen of Codex.
use strict;
use warnings;
use Cwd qw(getcwd);
use Digest::SHA qw(sha256_hex);
use File::Glob qw(bsd_glob);
use File::Path qw(make_path);
use IPC::Open2;
use JSON::PP;
use POSIX qw(strftime);

my ($dir, @args) = @ARGV;
# The board asks it for the usage while it also runs for a task. It knows none, and must not
# make the calls of the task a second time.
exit 1 if @args && $args[0] eq 'app-server';
if (@args == 1 && $args[0] eq '--version') {
    print "codex-cli 0.180.0\n";
    exit;
}
my $json = JSON::PP->new->utf8->canonical->allow_nonref;
my $home = $ENV{CODEX_HOME} || "$ENV{HOME}/.codex";
my $file = "$home/config.toml";
# What Codex calls the hooks that are in its arguments.
my $flags = '/<session-flags>/config.toml';
my %names = (
    SessionStart => 'session_start',
    PreToolUse => 'pre_tool_use',
    PostToolUse => 'post_tool_use',
    UserPromptSubmit => 'user_prompt_submit',
    Interrupt => 'interrupt',
    Stop => 'stop',
);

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

# The key of TOML at the start of the text, which it takes away.
sub key {
    my ($text) = @_;
    $$text =~ s/^\s*("(?:[^"\\]|\\.)*"|[\w-]+)\s*// or die "no key: $$text";
    my $key = $1;
    return $key =~ /^"/ ? $json->decode($key) : $key;
}

# The value of TOML at the start of the text, which it takes away.
sub value {
    my ($text) = @_;
    $$text =~ s/^\s+//;
    return $json->decode($1) if $$text =~ s/^("(?:[^"\\]|\\.)*")//;
    return $1 eq 'true' ? JSON::PP::true : JSON::PP::false if $$text =~ s/^(true|false)//;
    return $1 + 0 if $$text =~ s/^(\d+)//;
    if ($$text =~ s/^\[//) {
        my @items;
        until ($$text =~ s/^\s*\]//) {
            push @items, value($text);
            $$text =~ s/^\s*,//;
        }
        return \@items;
    }
    $$text =~ s/^\{// or die "not a value: $$text";
    my %table;
    until ($$text =~ s/^\s*\}//) {
        my $key = key($text);
        $$text =~ s/^=// or die "no value: $$text";
        $table{$key} = value($text);
        $$text =~ s/^\s*,//;
    }
    return \%table;
}

sub put {
    my ($table, $value, @path) = @_;
    my $last = pop @path;
    $table = $table->{$_} //= {} for @path;
    $table->{$last} = $value;
}

# The configuration of the user, which has a value in each line.
sub user_config {
    my (%config, @table);
    return \%config unless -e $file;
    for my $line (split /\n/, slurp($file)) {
        next if $line =~ /^\s*(?:#|$)/;
        my $is_table = $line =~ s/^\[//;
        my @path = key(\$line);
        push @path, key(\$line) while $line =~ s/^\.//;
        if ($is_table) {
            $line eq ']' or die "not a table: $line";
            @table = @path;
        } else {
            $line =~ s/^=// or die "no value: $line";
            put(\%config, value(\$line), @table, @path);
        }
    }
    return \%config;
}

sub hash {
    my ($event, $group, $hook) = @_;
    my %form = (event_name => $names{$event}, hooks => [{
        async => JSON::PP::false,
        timeout => 600,
        %$hook,
    }]);
    $form{matcher} = $group->{matcher} if defined $group->{matcher};
    return 'sha256:' . sha256_hex($json->encode(\%form));
}

# Every hook in a configuration for an event: its key, its hash, its matcher, and itself.
sub hooks_in {
    my ($config, $source, $event) = @_;
    my $groups = $config->{hooks}{$event} // [];
    my @found;
    for my $at (0 .. $#$groups) {
        my $hooks = $groups->[$at]{hooks};
        push @found, map { {
            key => "$source:$names{$event}:$at:$_",
            hash => hash($event, $groups->[$at], $hooks->[$_]),
            matcher => $groups->[$at]{matcher} // '',
            hook => $hooks->[$_],
        } } 0 .. $#$hooks;
    }
    return @found;
}

my $user = user_config();
if (@args && $args[0] eq 'trust') {
    open my $out, '>>', $file or die "$file: $!";
    for my $hook (map { hooks_in($user, $file, $_) } sort keys %names) {
        printf $out "[hooks.state.%s]\ntrusted_hash = \"%s\"\n",
            $json->encode($hook->{key}), $hook->{hash};
    }
    exit;
}

my $given = {};
my ($is_exec, $is_alone, $is_json) = (0, 0, 0);
my ($said, $resumed);
while (@args) {
    my $arg = shift @args;
    if ($arg eq '--') {
        $said = $args[-1] if @args;
        last;
    }
    shift @args if $arg eq '--sandbox';
    $is_json = 1 if $arg eq '--json';
    if ($arg eq 'resume') {
        $resumed = shift @args;
    } elsif ($arg ne 'exec' && $arg !~ /^-/) {
        $said = $arg;
    }
    if ($arg eq '-c' || $arg eq '--config') {
        # It splits the key at every dot, also inside quotes.
        my ($key, $value) = split /=/, shift @args, 2;
        put($given, value(\$value), split /\./, $key);
    }
    $is_exec = 1 if $arg eq 'exec';
    $is_alone = 1 if $arg eq '--no-daemon';
}
# It waits for the end of the input before it starts.
if ($is_exec && !-t STDIN) {
    1 while <STDIN>;
}
if (open my $refuses, '<', "$dir/refuses") {
    my $first = do { local $/; <$refuses> } // '';
    system '/bin/sh', '-c', $first if length $first;
    unlink "$dir/refuses" or die "$dir/refuses: $!";
    print STDERR "Not logged in\n";
    exit 1;
}

# It chooses the ID of a conversation itself, and takes what is no UUID for a name. If there is
# none of this name, it starts a new one.
my $uuid = qr/^[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}$/;
undef $resumed if defined $resumed && $resumed !~ $uuid;
my $session = $resumed
    // sprintf '%08x-%04x-7%03x-8%03x-%012x', map { int rand 1 << $_ } 32, 16, 12, 12, 47;
my ($transcript) = bsd_glob("$home/sessions/*/*/*/rollout-*-$session.jsonl");
if (defined $resumed && (!defined $transcript || -e "$dir/forgets")) {
    print STDERR 'Error: thread/resume: thread/resume failed: no rollout found for thread id '
        . "$session (code -32600)\n";
    exit 1;
}
sub record {
    my ($text) = @_;
    open my $file, '>>', $transcript or die "$transcript: $!";
    print $file $text;
    close $file or die "$transcript: $!";
}
if (!defined $resumed) {
    my $day = "$home/sessions/" . strftime('%Y/%m/%d', localtime);
    make_path($day);
    $transcript = "$day/rollout-" . strftime('%Y-%m-%dT%H-%M-%S', localtime) . "-$session.jsonl";
    record($json->encode({ type => 'session_meta', payload => { id => $session } }) . "\n");
}
if ($is_json) {
    local $| = 1;
    print $json->encode({ type => 'thread.started', thread_id => $session }) . "\n";
}

# Nobody knows whether the hooks of a run reach a server that is already there.
$given = {} unless $is_exec || $is_alone;
my %state = (%{ $user->{hooks}{state} // {} }, %{ $given->{hooks}{state} // {} });

# Why the hook blocks the operation, or nothing. Codex puts "Command blocked by PreToolUse
# hook: " in front of it for the agent.
sub refusal {
    my ($hook) = @_;
    my $pid = fork // die "fork: $!";
    if (!$pid) {
        open STDIN, '<', "$dir/input.json" or die $!;
        open STDOUT, '>', "$dir/stdout" or die $!;
        open STDERR, '>', "$dir/stderr" or die $!;
        exec $ENV{SHELL} || '/bin/sh', '-lc', $hook->{command} or exit 127;
    }
    waitpid $pid, 0;
    my ($code, $told, $said) = ($?, slurp("$dir/stderr"), slurp("$dir/stdout"));
    # Without a reason, a code of 2 blocks nothing.
    return $told =~ /\S/ ? $told : undef if $code >> 8 == 2;
    my $is_known = $said !~ /\S/ || eval { ref $json->decode($said) eq 'HASH' };
    return if $code == 0 && $is_known;
    return 'PreToolUse hook failed. This hook is configured to block continuation on failure.'
        if ($hook->{onFailure} // '') eq 'block';
    return;
}

# Runs the trusted hooks of the event with this input, and returns why the first one blocks,
# if one does. It says nothing about the others.
sub run_hooks {
    my ($event, %input) = @_;
    spew("$dir/input.json", {
        session_id => $session,
        transcript_path => $transcript,
        hook_event_name => $event,
        cwd => getcwd(),
        model => 'mock-model',
        permission_mode => 'default',
        %input,
    });
    my $tool = $input{tool_name} // '';
    my @hooks = grep {
        my $only = $_->{matcher};
        my $is_for = $only eq '' || $only eq '*' || $tool =~ /$only/;
        $is_for && ($state{ $_->{key} }{trusted_hash} // '') eq $_->{hash};
    } hooks_in($user, $file, $event), hooks_in($given, $flags, $event);
    my ($refusal) = grep { defined } map { scalar refusal($_->{hook}) } @hooks;
    return $refusal;
}

run_hooks('SessionStart', source => defined $resumed ? 'resume' : 'startup');

# Asks the MCP server in its arguments for a task. The server gets only a few variables, and those
# that the arguments name.
sub add_task {
    my ($title) = @_;
    my ($name) = keys %{ $given->{mcp_servers} };
    my $server = $given->{mcp_servers}{$name};
    my $approval = $server->{tools}{add_task}{approval_mode} // '';
    return "it would ask the person\n" if $approval ne 'approve';
    my %input = (title => $title, prompt => 'Do it.');
    my $refusal = run_hooks('PreToolUse',
        tool_name => "mcp__${name}__add_task", tool_input => \%input, tool_use_id => 'call-1');
    return $refusal if defined $refusal;
    my @names = (qw(HOME PATH SHELL USER), @{ $server->{env_vars} // [] });
    local %ENV = map { $_ => $ENV{$_} } grep { defined $ENV{$_} } @names;
    my $pid = open2(my $from, my $to, $server->{command}, @{ $server->{args} });
    my $answer;
    for ([initialize => { protocolVersion => '2025-06-18' }],
        ['tools/call' => { name => 'add_task', arguments => \%input }]) {
        my ($method, $params) = @$_;
        my %asks = (jsonrpc => '2.0', id => 1, method => $method, params => $params);
        print $to $json->encode(\%asks), "\n";
        $answer = $json->decode(scalar <$from>)->{result};
    }
    close $to;
    waitpid $pid, 0;
    return "$answer->{content}[0]{text}\n";
}

# A person talks with it. For each line, it says which commit Nook has told it, does what follows
# `run `, asks for a task with the title after `task `, and answers.
if (-e "$dir/talks") {
    local $| = 1;
    binmode STDOUT, ':utf8';
    print defined $resumed ? "goes on\n" : "is new\n";
    while (my $line = <STDIN>) {
        chomp $line;
        unlink "$dir/stdout";
        run_hooks('UserPromptSubmit', prompt => $line);
        my $told = -s "$dir/stdout" ? $json->decode(slurp("$dir/stdout")) : {};
        my $more = $told->{hookSpecificOutput}{additionalContext} // '';
        print "reads $1\n" while $more =~ /at the commit ([0-9a-f]{12})/g;
        record($json->encode({ type => 'user', message => $line }) . "\n");
        if ($line =~ /^run (.*)/) {
            my $command = $1;
            my $refusal = run_hooks('PreToolUse', tool_name => 'Bash',
                tool_input => { command => $command }, tool_use_id => 'call-1');
            print defined $refusal ? "$refusal\n" : `$command`;
        }
        print add_task($1) if $line =~ /^task (.*)/;
        run_hooks('Stop', stop_hook_active => JSON::PP::false, last_assistant_message => 'done');
        print "answer to <$line>\n";
    }
    exit;
}
record($json->encode({ type => 'user', message => $said }) . "\n") if defined $said;
my @lines = map { eval { $json->decode($_) } // () } split /\n/, slurp($transcript);
my @said = map { $_->{message} } grep { ref $_ eq 'HASH' && $_->{type} eq 'user' } @lines;
spew("$dir/remembered.json", \@said);
my @results;
for my $call (@{ $json->decode(slurp("$dir/calls.json")) }) {
    my ($tool, $input) = @$call;
    my %call = (
        turn_id => 'turn-1',
        tool_name => $tool,
        tool_input => $input,
        tool_use_id => 'call-' . (@results + 1),
    );
    my $refusal = run_hooks('PreToolUse', %call);
    push @results, [$tool, $refusal];
    next if defined $refusal;
    system '/bin/sh', '-c', $input->{command} if $tool eq 'Bash';
    run_hooks('PostToolUse', %call);
}
if (-e "$dir/says") {
    my $says = slurp("$dir/says");
    my %item = (id => 'item_1', type => 'agent_message', text => $says);
    print $is_json ? $json->encode({ type => 'item.completed', item => \%item }) : $says, "\n";
}
spew("$dir/results.json", \@results);
if (-e "$dir/failure") {
    record(slurp("$dir/transcript.jsonl"));
    print slurp("$dir/failure");
    exit 1;
}
