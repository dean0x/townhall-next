//! Small invented formats, with the words that `decision` does not use.

/// Each damage counts for itself, and the one warden answers in round 1.
pub const SURVEY: &str = r#"
format  = "survey"
version = 1
purpose = "Find the damage on a path."
limit   = "2h"
laps    = 1

[roles.walker]
seats = [2, 6]

[roles.warden]
seats = [1, 1]

[[step]]
name  = "walk"
kind  = "collect"
who   = "walker"
brief = "Write each damage that you see."
say   = [{ kind = "damage", max = 2, chars = 200 }]
close = { when = "all", need = 1, limit = "10m", short = "stop" }

[[step]]
name  = "replies"
kind  = "discuss"
who   = "warden"
brief = "Answer each damage."
show  = ["damage"]
say   = [{ kind = "reply", effect = "answer", to = "damage", max = "debts", chars = 200 }]
close = { when = "all", need = 0, limit = "10m", short = "go_on" }

[[step]]
name  = "weights"
kind  = "vote"
who   = "walker"
brief = "Give each damage a number."
show  = ["damage", "reply"]
say   = [{ kind = "weight", form = "score", on = "damage", range = [0, 5], reason = 100 }]
close = { when = "all", need = "half", limit = "10m", short = "stop" }

[result]
count = "each"
shift = ["weights"]
lists = ["open_objections"]
"#;

/// The routes come from `open`, and each seat gets one of them.
pub const ROUTES: &str = r#"
format  = "routes"
version = 1
purpose = "Compare the routes to the lake."
limit   = "2h"
laps    = 1

[roles.walker]
seats = [4, 8]

[[step]]
name  = "before"
kind  = "vote"
who   = "walker"
brief = "Give each route a number."
show  = ["route"]
say   = [{ kind = "mark", form = "score", on = "route", range = [0, 5], reason = 100 }]
close = { when = "all", need = 2, limit = "10m", short = "stop" }

[[step]]
name  = "claims"
kind  = "collect"
who   = "walker"
deal  = "route"
brief = "Write why your route is good."
show  = ["route"]
say   = [{ kind = "claim", to = "route", max = 1, chars = 200 }]
close = { when = "all", need = 2, limit = "10m", short = "stop" }

[[step]]
name  = "after"
same  = "before"
show  = ["claim", "route"]

[result]
count = "points"
shift = ["before", "after"]
lists = ["against"]
"#;

/// Each seat gives one number, and the middle one counts.
pub const LENGTH: &str = r#"
format  = "length"
version = 1
purpose = "Estimate the length of a path."
limit   = "2h"
laps    = 1

[roles.walker]
seats = [3, 9]

[[step]]
name  = "signs"
kind  = "collect"
who   = "walker"
brief = "Write what helps to estimate the length."
say   = [{ kind = "sign", max = 2, chars = 200 }]
close = { when = "all", need = 1, limit = "10m", short = "stop" }

[[step]]
name  = "estimate"
kind  = "vote"
who   = "walker"
brief = "Write one whole number."
show  = ["sign"]
say   = [{ kind = "number", form = "number", because = { kind = "sign", max = 2 }, reason = 100 }]
close = { when = "all", need = 2, limit = "10m", short = "stop" }

[result]
count = "median"
shift = ["estimate"]
lists = ["facts_not_shown"]
"#;
