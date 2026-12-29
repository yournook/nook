# Stands in for Claude Code as the lead of a project or a group, in the tests of `nook lead` and in
# scripts/e2e.sh. claude.pl stands in for the one that does the tasks.
#
# It runs the hooks that it is given, as Claude Code does. For each line that a person types, it says
# which commit Nook has told it, does what follows `run `, asks its MCP server for a task with the
# title after `task `, and answers. After `task for `, there is the name of the project first. After
# `plan ` or `plan for ` and a project, there is the name of a file in the home directory with the
# plan that it drafts. After `suggest `, there is the issue from which it suggests a task. After
# `small `, there is the step that it takes, the number of the stopped task, and the reason. If Nook
# starts it with a message, it suggests a task from #52 and leaves out #53. With any other prompt, it
# is the agent of a task.
#
# Needs perl with JSON::PP.
use strict;
use warnings;
use IPC::Open2;
use JSON::PP;
$| = 1;
binmode STDOUT, ':utf8';
my %option;
while (@ARGV) {
    my $name = shift;
    last if $name eq '--';
    $option{$name} = shift if $name =~ /^--(settings|mcp-config|session-id|resume)$/;
}
sub read_json {
    open my $file, '<', $_[0] or die "no $_[0]: $!";
    local $/;
    return decode_json(<$file>);
}
my $settings = read_json($option{'--settings'});

my $calls = 0;
sub call_tool {
    my ($name, %arguments) = @_;
    $calls++;
    my ($server) = values %{ read_json($option{'--mcp-config'})->{mcpServers} };
    my $pid = open2(my $from, my $to, $server->{command}, @{ $server->{args} });
    my $ask = sub {
        my ($method, $params) = @_;
        print $to encode_json({
            jsonrpc => '2.0', id => 1, method => $method, params => $params,
        }), "\n";
        return decode_json(scalar <$from>)->{result};
    };
    $ask->('initialize', { protocolVersion => '2025-06-18' });
    grep { $_->{name} eq $name } @{ $ask->('tools/list', {})->{tools} } or die "no $name";
    my $answer = $ask->('tools/call', {
        name => $name,
        arguments => \%arguments,
        _meta => { 'claudecode/toolUseId' => "toolu_$calls" },
    });
    close $to;
    waitpid $pid, 0;
    print "$answer->{content}[0]{text}\n";
}

my $session = $option{'--session-id'} // $option{'--resume'};
my $transcript = "$ENV{HOME}/$session.jsonl";

sub hook {
    my ($event, %more) = @_;
    my $input = "$ENV{HOME}/input-$$";
    open my $file, '>', $input or die "no input: $!";
    print $file encode_json({
        hook_event_name => $event, session_id => $session, transcript_path => $transcript, %more,
    });
    close $file;
    my $said = '';
    for my $hook (map { @{ $_->{hooks} } } @{ $settings->{hooks}{$event} || [] }) {
        my @command = ('sh', '-c', 'exec < "$1"; eval "$2"', 'sh', $input, $hook->{command});
        open my $answer, '-|', @command or die "no hook: $!";
        local $/;
        $said .= <$answer> // '';
        close $answer;
    }
    return $said;
}

sub suggest {
    my ($issue, @left_out) = @_;
    call_tool('read_issues');
    my %task = (
        issue => $issue + 0, title => 'Limit it', prompt => 'Count the tries.', goal => 'It is safe.',
        done_when => 'A test shows it.', reason => 'Nothing blocks it.',
    );
    call_tool('suggest_tasks', tasks => [\%task], left_out => \@left_out);
}

my $prompt = shift;
if (defined $prompt && $prompt !~ /^This message is from Nook/) {
    # It is the agent of a task, and does its work.
    open my $file, '>', 'work' or die "no file: $!";
    print $file "done\n";
    close $file;
    exit 0;
}
hook('SessionStart', source => 'startup');
print $option{'--resume'} ? "goes on\n" : "is new\n";
if (defined $prompt) {
    hook('UserPromptSubmit', prompt => $prompt);
    suggest(52, { issue => 53, reason => '#99 blocks it' });
    hook('Stop', stop_hook_active => JSON::PP::false, last_assistant_message => 'done');
}
while (my $line = <STDIN>) {
    chomp $line;
    my $answer = decode_json(hook('UserPromptSubmit', prompt => $line));
    my $told = $answer->{hookSpecificOutput}{additionalContext};
    print "reads $1\n" while $told =~ /at the commit ([0-9a-f]{12})/g;
    open my $file, '>>', $transcript or die "no transcript: $!";
    print $file "{\"type\":\"user\"}\n";
    close $file;
    system 'sh', '-c', $1 if $line =~ /^run (.*)/;
    if ($line =~ /^task for (\S+) (.*)/) {
        call_tool('add_task', title => $2, prompt => 'Do it.', project => $1);
    } elsif ($line =~ /^task (.*)/) {
        call_tool('add_task', title => $1, prompt => 'Do it.');
    } elsif ($line =~ /^plan (?:for (\S+) )?(.*)/) {
        my @project = defined $1 ? (project => $1) : ();
        open my $file, '<', "$ENV{HOME}/$2" or die "no $2: $!";
        my $toml = do { local $/; <$file> };
        call_tool('draft_plan', plan => $toml, @project);
    } elsif ($line =~ /^suggest (\d+)$/) {
        suggest($1);
    } elsif ($line =~ /^small (\w+) (\d+) (.*)/) {
        my %text = $1 eq 'fix' ? (text => "Look at $3.") : ();
        call_tool('read_stopped_tasks', task => $2 + 0);
        call_tool('take_small_step', task => $2 + 0, step => $1, reason => $3, %text);
    }
    hook('Stop', stop_hook_active => JSON::PP::false, last_assistant_message => 'done');
    print "answer to <$line>\n";
}
