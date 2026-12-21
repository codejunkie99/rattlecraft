//! The help texts.

const ROOTS: &str = "
      --read-root <dir>     Read files only in this folder
      --write-root <dir>    Write files only in this folder (give both options)";

const SAVE: &str = "
      --quality <1-100>     Quality of JPEG files (default 92)
      --scale <1-1600>      Size of the output in percent (default 100)";

struct Topic {
    name: &'static str,
    summary: &'static str,
    usage: &'static str,
    details: &'static str,
    save: bool,
    roots: bool,
}

const TOPICS: &[Topic] = &[
    Topic {
        name: "info",
        summary: "Print the size, the layers and the histogram as JSON",
        usage: "info <in> [--tree]",
        details: "
      --tree                Add the layers as a tree with all their properties",
        save: false,
        roots: true,
    },
    Topic {
        name: "convert",
        summary: "Write a file in one or more other formats",
        usage: "convert <in> <out>...",
        details: "
      --out <file>, -o      One more output file",
        save: true,
        roots: true,
    },
    Topic {
        name: "open",
        summary: "As convert, but without an output it prints the document as JSON",
        usage: "open <in> [<out>...]",
        details: "
      --out <file>, -o      One more output file",
        save: true,
        roots: true,
    },
    Topic {
        name: "run",
        summary: "Run commands on a file",
        usage: "run [<in>] <command> [--params <json|@file>] ... [--out <out>]...",
        details: "
      --params <json|@file> Parameters of the command before this option
      --cmd <command>       The old form of <command>
      --out <file>, -o      Output file. Without it the program prints the results as JSON
      --json                Print the results as JSON, also with --out

A command is an id from `rattlecraft-cli commands` or a tool of the MCP server, for example
new_document, select_layer or paint_stroke. Without <in> the document is empty and has
1280x720 pixels. The program checks all commands before it runs the first one.",
        save: true,
        roots: true,
    },
    Topic {
        name: "script",
        summary: "Run commands from a file with one JSON object on each line",
        usage: "script <file.jsonl|-> [--in <in>] [--out <out>]...",
        details: "
      --in <file>           Input file
      --out <file>, -o      Output file. Without it the program prints the results as JSON
      --json                Print the results as JSON, also with --out

A line is, for example, {\"command\": \"filter.blur.gaussianBlur\", \"params\": {\"radius\": 4}}.
Empty lines and lines that start with # are comments. `-` reads the script from stdin.",
        save: true,
        roots: true,
    },
    Topic {
        name: "batch",
        summary: "Run commands on all files of a folder",
        usage: "batch --in <dir> --out <dir> [<command> [--params <json|@file>]]...",
        details: "
      --actions <file>      JSON array with {\"id\", \"params\"} objects, or an action file
      --script <file>       Script with one JSON object on each line
      --pattern <pattern>   File names, for example \"*.png,*.jpg\". * and ? are wildcards
      --recursive           Include the folders below <dir>
      --format <extension>  Output format (default: the format of the input)
      --name <template>     Output name with {stem}, {ext} and {index}
      --overwrite           Permit an output that replaces its input
      --stop-on-error       Stop at the first file that fails
      --verbose             Print one line for each file

The program skips files that are not images. With --pattern such a file is an error.",
        save: true,
        roots: true,
    },
    Topic {
        name: "commands",
        summary: "Print the commands with their parameters",
        usage: "commands [<words>] [--menu <menu>] [--json]",
        details: "
      --search <words>      Print only the commands that match these words
      --menu <menu>         Print only the commands of this menu
      --json                Print JSON. This is the default if stdout is not a terminal",
        save: false,
        roots: false,
    },
    Topic {
        name: "formats",
        summary: "Print the file formats",
        usage: "formats [--json]",
        details: "
      --json                Print JSON",
        save: false,
        roots: false,
    },
    Topic {
        name: "render",
        summary: "Write a small PNG picture of a file",
        usage: "render <in> --out <file.png>",
        details: "
      --max-size <1-2048>   Longest side in pixels (default 1024)
      --region <x,y,w,h>    Show only this part of the document
      --background <name>   transparent (default), checker, white or black",
        save: false,
        roots: true,
    },
    Topic {
        name: "demo",
        summary: "Write the showcase document",
        usage: "demo <out>...",
        details: "",
        save: true,
        roots: true,
    },
    Topic {
        name: "control",
        summary: "Read JSON requests from stdin and write JSON answers to stdout",
        usage: "control [<in>] --read-root <dir> --write-root <dir>",
        details: "
      --read-root <dir>        The program reads files only in this folder
      --write-root <dir>       The program writes files only in this folder
      --max-message-bytes <n>  Longest request (default 4194304)

Both folders must exist and must be absolute paths, as for `mcp`. The names
--automation-read-root and --automation-write-root have the same effect. Without <in>, the
document is empty and has 1280x720 pixels.

Request:  {\"id\": 1, \"command\": \"image.adjustments.invert\", \"params\": {}}
Answer:   {\"id\": 1, \"ok\": true, \"result\": {...}}
          {\"id\": 1, \"ok\": false, \"error\": {\"code\": \"failed\", \"message\": \"...\"}}
Events:   {\"event\": \"ready\" | \"changed\" | \"progress\", ...}
The program stops at the end of stdin.",
        save: false,
        roots: false,
    },
    Topic {
        name: "mcp",
        summary: "Run the Model Context Protocol server on stdin and stdout",
        usage: "mcp --headless --automation-read-root <dir> --automation-write-root <dir>",
        details: "
      --automation-read-root <dir>   The server reads files only in this folder
      --automation-write-root <dir>  The server writes files only in this folder
      --max-message-bytes <n>        Longest message (default 4194304)
      --window <RattleCraft>         Start this program and use its open documents
      --window-timeout <1-3600>      Longest time for one tool call in seconds (default 60)

The window ends with the server. Both folders must exist and must be absolute paths. The short names --read-root and
--write-root have the same effect. --headless has no effect. It is there for old scripts.",
        save: false,
        roots: false,
    },
];

const EXIT_CODES: &str =
    "Exit codes: 0 success, 1 an operation failed, 2 wrong use, 3 an input cannot be read,
4 an output cannot be written. Errors go to stderr.";

pub fn general() -> String {
    let mut text = format!(
        "rattlecraft-cli {} - RattleCraft without a user interface\n\nUsage: rattlecraft-cli <subcommand> [options]\n\nSubcommands:\n",
        env!("CARGO_PKG_VERSION")
    );
    for t in TOPICS {
        text.push_str(&format!("  {:<10} {}\n", t.name, t.summary));
    }
    text.push_str("\n`rattlecraft-cli <subcommand> --help` shows the options.\n");
    text.push_str(EXIT_CODES);
    text
}

pub fn topic(name: &str) -> Option<String> {
    let t = TOPICS.iter().find(|t| t.name == name)?;
    let mut text = format!("{}.\n\nUsage: rattlecraft-cli {}\n", t.summary, t.usage);
    let (options, notes) = t.details.split_once("\n\n").unwrap_or((t.details, ""));
    text.push_str(options);
    for (part, wanted) in [(SAVE, t.save), (ROOTS, t.roots)] {
        if wanted {
            text.push_str(part);
        }
    }
    if !notes.is_empty() {
        text.push_str("\n\n");
        text.push_str(notes);
    }
    text.push_str("\n\n");
    text.push_str(EXIT_CODES);
    Some(text)
}
