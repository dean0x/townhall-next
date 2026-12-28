//! Read the built-in format language.

use std::collections::BTreeMap;
use std::fmt;
use std::time::Duration;

use toml::{Table, Value};

const BUILTIN: [(&str, &str); 7] = [
    ("decision", include_str!("../formats/decision.toml")),
    ("review", include_str!("../formats/review.toml")),
    ("devil", include_str!("../formats/devil.toml")),
    ("forecast", include_str!("../formats/forecast.toml")),
    ("cause", include_str!("../formats/cause.toml")),
    ("debate", include_str!("../formats/debate.toml")),
    ("retro", include_str!("../formats/retro.toml")),
];

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum FormatError {
    UnknownFormat,
    Syntax,
    UnknownKey(String),
    NotYet(&'static str),
    Invalid(&'static str),
}

impl fmt::Display for FormatError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownFormat => {
                let names: Vec<_> = Format::names().collect();
                write!(
                    f,
                    "Unknown format. Run hall open again with one of these names: {}.",
                    names.join(", ")
                )
            }
            Self::Syntax => {
                f.write_str("Invalid format text. Run hall open with a built-in format name.")
            }
            Self::UnknownKey(key) => write!(
                f,
                "Unknown format key: {key}. Run hall open with a built-in format name."
            ),
            Self::NotYet(key) => write!(f, "{key} is not yet possible in this version"),
            Self::Invalid(key) => write!(
                f,
                "Invalid format field: {key}. Run hall open with a built-in format name."
            ),
        }
    }
}

impl std::error::Error for FormatError {}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Format {
    source: String,
    name: String,
    version: u32,
    purpose: String,
    limit: Duration,
    laps: u16,
    roles: BTreeMap<String, Role>,
    steps: Vec<Step>,
    result: ResultRule,
    uses: BTreeMap<String, Use>,
}

impl Format {
    pub fn builtin(name: &str) -> Result<Self, FormatError> {
        let (_, source) = BUILTIN
            .iter()
            .find(|(known, _)| *known == name)
            .ok_or(FormatError::UnknownFormat)?;
        Self::parse(source)
    }

    pub fn names() -> impl Iterator<Item = &'static str> {
        BUILTIN.iter().map(|(name, _)| *name)
    }

    pub fn parse(source: &str) -> Result<Self, FormatError> {
        parse_format(source)
    }

    pub fn source(&self) -> &str {
        &self.source
    }
    pub fn name(&self) -> &str {
        &self.name
    }
    pub fn version(&self) -> u32 {
        self.version
    }
    pub fn purpose(&self) -> &str {
        &self.purpose
    }
    pub fn limit(&self) -> Duration {
        self.limit
    }
    pub fn laps(&self) -> u16 {
        self.laps
    }
    pub fn roles(&self) -> &BTreeMap<String, Role> {
        &self.roles
    }
    pub fn steps(&self) -> &[Step] {
        &self.steps
    }
    pub fn result(&self) -> &ResultRule {
        &self.result
    }

    pub(crate) fn use_of(&self, kind: &str) -> Option<Use> {
        self.uses.get(kind).copied()
    }

    /// The kind that the counted vote is about.
    pub(crate) fn item(&self) -> Option<&str> {
        self.kinds(Use::Item).next()
    }

    pub(crate) fn kinds(&self, wanted: Use) -> impl Iterator<Item = &str> {
        self.uses
            .iter()
            .filter(move |&(_, &found)| found == wanted)
            .map(|(kind, _)| kind.as_str())
    }

    /// The kinds that need an answer.
    pub(crate) fn answered(&self) -> impl Iterator<Item = &str> {
        self.steps
            .iter()
            .flat_map(|step| &step.say)
            .filter_map(Say::answers)
    }

    /// The rule of the counted vote.
    pub(crate) fn counted_rule(&self) -> Option<&Say> {
        self.steps.get(self.result.counted)?.say.first()
    }

    pub(crate) fn rounds(&self, step: &Step) -> u16 {
        if step.again.is_some() { self.laps } else { 1 }
    }

    pub(crate) fn role(&self, step: &Step) -> Option<&Role> {
        self.roles.get(&step.who.role)
    }

    /// How many seats belong to a role with one seat. They are the last ones.
    pub(crate) fn single_seats(&self) -> u16 {
        self.roles
            .values()
            .filter(|role| role.is_single())
            .fold(0, |sum, _| sum + 1)
    }

    /// The least and the largest number of seats of a talk.
    pub fn seat_range(&self) -> (u16, u16) {
        self.roles
            .values()
            .filter(|role| !role.is_ruling())
            .fold((0, 0), |(low, high), role| {
                (
                    low.saturating_add(role.seats.0),
                    high.saturating_add(role.seats.1),
                )
            })
    }

    /// How many seats a step asks, in a talk of `seats` seats with `given` options. Each group has
    /// its own panel.
    pub(crate) fn asked(&self, step: &Step, seats: u16, given: usize, groups: u16) -> Option<u16> {
        let role = self.role(step)?;
        if role.seats.1 == 1 {
            return Some(1);
        }
        let many = seats.checked_sub(self.single_seats())?;
        match step.who.scope {
            Scope::All => Some(many),
            Scope::Draw(n) => Some(n.saturating_sub(u16::try_from(given).ok()?).min(many)),
            Scope::Panel => (0..groups)
                .map(|group| role.panel_size(many / groups + u16::from(group < many % groups)))
                .sum(),
        }
    }
}

/// What the texts of a kind are for. The rules decide it, never the name of the kind.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Use {
    /// The counted vote is about it.
    Item,
    Against,
    Answer,
    /// Each other text of a collect step.
    Material,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Role {
    pub seats: (u16, u16),
    pub panel: Option<Panel>,
}

impl Role {
    pub fn panel_size(&self, seats: u16) -> Option<u16> {
        self.panel.map(|panel| match panel.all_up_to {
            Some(all) if seats <= all => seats,
            _ => panel.draw.min(seats),
        })
    }

    /// A person has this role, not a seat.
    pub(crate) fn is_ruling(&self) -> bool {
        self.seats == (0, 1)
    }

    pub(crate) fn is_single(&self) -> bool {
        self.seats == (1, 1)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Panel {
    pub draw: u16,
    pub all_up_to: Option<u16>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Step {
    pub name: String,
    pub kind: StepKind,
    pub who: Who,
    pub brief: Brief,
    pub say: Vec<Say>,
    pub show: Option<Vec<String>>,
    /// Each seat gets one item of this kind, and the items come from `open`.
    pub deal: Option<String>,
    pub close: Close,
    pub again: Option<String>,
}

impl Step {
    /// The name as a person reads it. A command takes `name` itself.
    pub(crate) fn title(&self) -> String {
        self.name.replace('_', " ")
    }

    pub(crate) fn is_ruling(&self) -> bool {
        self.say
            .iter()
            .any(|say| matches!(say.form, Form::Pick { .. }))
    }

    pub(crate) fn rules(&self, round: u16) -> impl Iterator<Item = &Say> {
        self.say
            .iter()
            .filter(move |say| say.lap.is_none_or(|lap| lap == round))
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StepKind {
    Collect,
    Discuss,
    Vote,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Who {
    pub role: String,
    pub scope: Scope,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Scope {
    All,
    Draw(u16),
    Panel,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Brief {
    One(String),
    ByLap(Vec<String>),
}

impl Brief {
    pub fn for_lap(&self, lap: u16) -> Option<&str> {
        let index = usize::from(lap.checked_sub(1)?);
        match self {
            Self::One(text) => Some(text),
            Self::ByLap(texts) => texts.get(index).map(String::as_str),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Say {
    pub kind: String,
    pub lap: Option<u16>,
    pub max: Maximum,
    pub form: Form,
    pub because: Option<Because>,
}

impl Say {
    /// The kind that this rule answers.
    pub(crate) fn answers(&self) -> Option<&str> {
        match &self.form {
            Form::Text {
                to,
                effect: Effect::Answer,
                ..
            } => to.as_deref(),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Maximum {
    Fixed(u16),
    Debts,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Form {
    Text {
        chars: u16,
        to: Option<String>,
        effect: Effect,
    },
    Score {
        on: String,
        range: (i16, i16),
        reason: u16,
        /// A vote can name the items that say the same.
        same: bool,
    },
    Pick {
        on: String,
        reason: u16,
    },
    Number {
        reason: u16,
    },
}

impl Form {
    /// The kind that a vote is about.
    pub fn on(&self) -> Option<&str> {
        match self {
            Self::Score { on, .. } | Self::Pick { on, .. } => Some(on),
            Self::Text { .. } | Self::Number { .. } => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Effect {
    None,
    Against,
    Answer,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Because {
    pub kind: String,
    pub max: u16,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Close {
    pub need: Need,
    pub given: bool,
    pub limit: Duration,
    pub short: Short,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Need {
    Fixed(u16),
    Half,
}

impl Need {
    pub fn required(self, seats: u16) -> u16 {
        match self {
            Self::Fixed(n) => n,
            Self::Half => seats.div_ceil(2),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Short {
    Stop,
    GoOn,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ResultRule {
    pub count: Count,
    /// The vote before the discussion, if the format has two votes.
    pub first: Option<usize>,
    pub counted: usize,
    pub lists: Vec<ResultList>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Count {
    Points,
    /// Each item counts for itself, so no item wins.
    Each,
    Median,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ResultList {
    Against,
    OpenObjections,
    FactsNotShown,
}

type Parsed<T> = Result<T, FormatError>;

struct Fields<'a>(&'a Table);

impl<'a> Fields<'a> {
    fn check(table: &'a Table, current: &[&str], later: &[&'static str]) -> Parsed<Self> {
        for key in table.keys() {
            if let Some(&deferred) = later.iter().find(|&&deferred| key == deferred) {
                return Err(FormatError::NotYet(deferred));
            }
            if !current.contains(&key.as_str()) {
                return Err(FormatError::UnknownKey(crate::text::escape(key)));
            }
        }
        Ok(Self(table))
    }

    fn get(&self, key: &'static str) -> Parsed<&'a Value> {
        self.0.get(key).ok_or(FormatError::Invalid(key))
    }

    fn optional<T>(
        &self,
        key: &'static str,
        parse: impl FnOnce(&'a Value, &'static str) -> Parsed<T>,
    ) -> Parsed<Option<T>> {
        self.0.get(key).map(|value| parse(value, key)).transpose()
    }

    fn read<T>(
        &self,
        key: &'static str,
        parse: impl FnOnce(&'a Value, &'static str) -> Parsed<T>,
    ) -> Parsed<T> {
        parse(self.get(key)?, key)
    }

    fn inherit<T: Clone>(
        &self,
        key: &'static str,
        base: Option<&T>,
        parse: impl FnOnce(&'a Value, &'static str) -> Parsed<T>,
    ) -> Parsed<T> {
        self.optional(key, parse)?
            .or_else(|| base.cloned())
            .ok_or(FormatError::Invalid(key))
    }
}

fn parse_format(source: &str) -> Parsed<Format> {
    // The TOML library reads the syntax without a writer.
    let root: Table = source.parse().map_err(|_| FormatError::Syntax)?;
    let fields = Fields::check(
        &root,
        &[
            "format", "version", "purpose", "limit", "laps", "roles", "step", "result",
        ],
        &[],
    )?;
    let version = fields.read("version", number)?;
    if version != 1 {
        return Err(FormatError::NotYet("format version"));
    }
    let laps = fields.read("laps", positive)?;
    let roles = fields.read("roles", parse_roles)?;
    let mut steps = Vec::new();
    for value in fields.read("step", array)? {
        steps.push(parse_step(value, &steps, &roles, laps)?);
    }
    check_links(&steps)?;
    let result = parse_result(fields.get("result")?, &steps)?;
    Ok(Format {
        source: source.into(),
        name: fields.read("format", name)?,
        version,
        purpose: fields.read("purpose", nonblank)?,
        limit: fields.read("limit", duration)?,
        laps,
        roles,
        uses: find_uses(&steps, &result),
        result,
        steps,
    })
}

fn find_uses(steps: &[Step], result: &ResultRule) -> BTreeMap<String, Use> {
    let item = steps
        .get(result.counted)
        .and_then(|step| step.say.first()?.form.on());
    let mut uses: BTreeMap<_, _> = item
        .map(|kind| (kind.to_owned(), Use::Item))
        .into_iter()
        .collect();
    for step in steps {
        for say in &step.say {
            let found = match &say.form {
                Form::Text { effect, .. } => match effect {
                    Effect::Against => Use::Against,
                    Effect::Answer => Use::Answer,
                    Effect::None if step.kind == StepKind::Collect => Use::Material,
                    Effect::None => continue,
                },
                Form::Score { .. } | Form::Pick { .. } | Form::Number { .. } => continue,
            };
            uses.entry(say.kind.clone()).or_insert(found);
        }
    }
    uses
}

fn parse_roles(value: &Value, key: &'static str) -> Parsed<BTreeMap<String, Role>> {
    let roles = table(value, key)?;
    if roles.is_empty() {
        return Err(FormatError::Invalid(key));
    }
    roles
        .iter()
        .map(|(key, value)| {
            check_name(key, "roles")?;
            let fields = Fields::check(
                table(value, "roles")?,
                &["seats", "panel", "all_up_to"],
                &["not", "load", "unique"],
            )?;
            let seats = fields.read("seats", range::<u16>)?;
            let draw = fields.optional("panel", positive)?;
            let all_up_to = fields.optional("all_up_to", positive)?;
            if let Some(n) = draw {
                if n > seats.1 {
                    return Err(FormatError::Invalid("panel"));
                }
            } else if all_up_to.is_some() {
                return Err(FormatError::Invalid("all_up_to"));
            }
            let panel = draw.map(|draw| Panel { draw, all_up_to });
            Ok((key.clone(), Role { seats, panel }))
        })
        .collect()
}

fn parse_step(
    value: &Value,
    prior: &[Step],
    roles: &BTreeMap<String, Role>,
    laps: u16,
) -> Parsed<Step> {
    let fields = Fields::check(
        table(value, "step")?,
        &[
            "name", "kind", "who", "brief", "say", "show", "deal", "same", "close", "again",
        ],
        &["see", "per", "enough", "on_limit"],
    )?;
    let step_name = fields.read("name", name)?;
    if prior.iter().any(|step| step.name == step_name) {
        return Err(FormatError::Invalid("name"));
    }
    let base = fields
        .optional("same", string)?
        .map(|same| {
            prior
                .iter()
                .find(|step| step.name == same)
                .ok_or(FormatError::Invalid("same"))
        })
        .transpose()?;
    let kind = fields.inherit("kind", base.map(|step| &step.kind), parse_kind)?;
    let who = fields.inherit("who", base.map(|step| &step.who), |value, key| {
        parse_who(value, key, roles)
    })?;
    let brief = fields.inherit("brief", base.map(|step| &step.brief), |value, key| {
        parse_brief(value, key, laps)
    })?;
    let say = fields.inherit("say", base.map(|step| &step.say), |value, key| {
        array(value, key)?
            .iter()
            .map(|value| parse_say(value, laps))
            .collect()
    })?;
    let show = fields
        .optional("show", |value, key| {
            array(value, key)?
                .iter()
                .map(|value| name(value, key))
                .collect()
        })?
        .or_else(|| base.and_then(|step| step.show.clone()));
    let deal = fields
        .optional("deal", name)?
        .or_else(|| base.and_then(|step| step.deal.clone()));
    let close = fields.inherit("close", base.map(|step| &step.close), parse_close)?;
    let again = fields
        .optional("again", parse_again)?
        .or_else(|| base.and_then(|step| step.again.clone()));
    if say.is_empty()
        || say
            .iter()
            .any(|rule| matches!(rule.form, Form::Text { .. }) == (kind == StepKind::Vote))
    {
        return Err(FormatError::Invalid("say"));
    }
    Ok(Step {
        name: step_name,
        kind,
        who,
        brief,
        say,
        show,
        deal,
        close,
        again,
    })
}

fn parse_kind(value: &Value, key: &'static str) -> Parsed<StepKind> {
    match string(value, key)? {
        "collect" => Ok(StepKind::Collect),
        "discuss" => Ok(StepKind::Discuss),
        "vote" => Ok(StepKind::Vote),
        _ => Err(FormatError::Invalid(key)),
    }
}

fn parse_who(value: &Value, key: &'static str, roles: &BTreeMap<String, Role>) -> Parsed<Who> {
    let text = string(value, key)?;
    let (role, selection) = match text.split_once(':') {
        Some((role, selection)) => (role, Some(selection)),
        None => (text, None),
    };
    let seats = roles.get(role).ok_or(FormatError::Invalid(key))?;
    let scope = match selection {
        None => Scope::All,
        Some("panel") if seats.panel.is_some() => Scope::Panel,
        Some(n) => Scope::Draw(
            n.parse()
                .ok()
                .filter(|n| *n > 0 && *n <= seats.seats.1)
                .ok_or(FormatError::Invalid(key))?,
        ),
    };
    Ok(Who {
        role: role.into(),
        scope,
    })
}

fn parse_brief(value: &Value, key: &'static str, laps: u16) -> Parsed<Brief> {
    if let Some(items) = value.as_array() {
        if items.len() != usize::from(laps) {
            return Err(FormatError::Invalid(key));
        }
        let texts = items
            .iter()
            .map(|item| nonblank(item, key))
            .collect::<Parsed<_>>()?;
        return Ok(Brief::ByLap(texts));
    }
    nonblank(value, key).map(Brief::One)
}

fn parse_close(value: &Value, key: &'static str) -> Parsed<Close> {
    let fields = Fields::check(
        table(value, key)?,
        &["when", "need", "given", "limit", "short"],
        &["enough", "on_limit"],
    )?;
    match fields.read("when", string)? {
        "all" => (),
        "settled" | "agreed" => return Err(FormatError::NotYet("when")),
        _ => return Err(FormatError::Invalid("when")),
    }
    let short = match fields.read("short", string)? {
        "stop" => Short::Stop,
        "go_on" => Short::GoOn,
        "tie" => return Err(FormatError::NotYet("short")),
        _ => return Err(FormatError::Invalid("short")),
    };
    let need = match fields.get("need")? {
        Value::String(text) if text == "half" => Need::Half,
        value => Need::Fixed(number(value, "need")?),
    };
    let given = fields.optional("given", |value, key| {
        value.as_bool().ok_or(FormatError::Invalid(key))
    })? == Some(true);
    Ok(Close {
        need,
        given,
        limit: fields.read("limit", duration)?,
        short,
    })
}

fn parse_again(value: &Value, key: &'static str) -> Parsed<String> {
    let fields = Fields::check(table(value, key)?, &["to", "while"], &[])?;
    if fields.read("while", string)? != "new" {
        return Err(FormatError::NotYet("while"));
    }
    fields.read("to", name)
}

fn parse_say(value: &Value, laps: u16) -> Parsed<Say> {
    let fields = Fields::check(
        table(value, "say")?,
        &[
            "kind", "lap", "max", "to", "effect", "form", "range", "on", "because", "reason",
            "chars", "same",
        ],
        &["tie", "value", "picks", "axes"],
    )?;
    let lap = fields.optional("lap", positive)?;
    if lap.is_some_and(|lap: u16| lap > laps) {
        return Err(FormatError::Invalid("lap"));
    }
    let effect = match fields.optional("effect", string)? {
        None | Some("none") => Effect::None,
        Some("against") => Effect::Against,
        Some("answer") => Effect::Answer,
        Some("for" | "ask" | "replace" | "join" | "accept" | "withdraw" | "causes") => {
            return Err(FormatError::NotYet("effect"));
        }
        Some(_) => return Err(FormatError::Invalid("effect")),
    };
    let form = parse_form(&fields, effect)?;
    let max = match fields.0.get("max") {
        Some(Value::String(text)) if text == "debts" && effect == Effect::Answer => Maximum::Debts,
        Some(value) => Maximum::Fixed(positive(value, "max")?),
        None if matches!(form, Form::Text { .. }) => return Err(FormatError::Invalid("max")),
        None => Maximum::Fixed(1),
    };
    if !matches!(form, Form::Text { .. }) && max != Maximum::Fixed(1) {
        return Err(FormatError::Invalid("max"));
    }
    Ok(Say {
        kind: fields.read("kind", name)?,
        lap,
        max,
        form,
        because: fields.optional("because", parse_because)?,
    })
}

fn parse_form(fields: &Fields<'_>, effect: Effect) -> Parsed<Form> {
    let form = fields.optional("form", string)?;
    if matches!(form, Some("rank" | "share" | "consent")) {
        return Err(FormatError::NotYet("form"));
    }
    let reject = |keys: &[&'static str]| {
        keys.iter()
            .find(|key| fields.0.contains_key(**key))
            .map_or(Ok(()), |key| Err(FormatError::Invalid(key)))
    };
    match form {
        None => {
            reject(&["on", "range", "reason", "same"])?;
            let to = fields.optional("to", name)?;
            if effect != Effect::None && to.is_none() {
                return Err(FormatError::Invalid("to"));
            }
            Ok(Form::Text {
                chars: fields.read("chars", positive)?,
                to,
                effect,
            })
        }
        Some("score" | "pick") => {
            reject(&["to", "effect", "chars"])?;
            let on = fields.read("on", name)?;
            let reason = fields.read("reason", positive)?;
            if form == Some("score") {
                Ok(Form::Score {
                    on,
                    range: fields.read("range", range)?,
                    reason,
                    same: fields.optional("same", boolean)?.unwrap_or_default(),
                })
            } else {
                reject(&["range", "same"])?;
                Ok(Form::Pick { on, reason })
            }
        }
        Some("number") => {
            reject(&["to", "effect", "chars", "on", "range", "same"])?;
            Ok(Form::Number {
                reason: fields.read("reason", positive)?,
            })
        }
        _ => Err(FormatError::Invalid("form")),
    }
}

fn parse_because(value: &Value, key: &'static str) -> Parsed<Because> {
    let fields = Fields::check(table(value, key)?, &["kind", "max"], &[])?;
    Ok(Because {
        kind: fields.read("kind", name)?,
        max: fields.read("max", positive)?,
    })
}

fn parse_result(value: &Value, steps: &[Step]) -> Parsed<ResultRule> {
    let fields = Fields::check(table(value, "result")?, &["count", "shift", "lists"], &[])?;
    let count = match fields.read("count", string)? {
        "points" => Count::Points,
        "each" => Count::Each,
        "median" => Count::Median,
        _ => return Err(FormatError::NotYet("count")),
    };
    let index = |value| -> Parsed<usize> {
        let name = string(value, "shift")?;
        steps
            .iter()
            .position(|step| step.name == name && step.kind == StepKind::Vote)
            .ok_or(FormatError::Invalid("shift"))
    };
    let (first, counted) = match fields.read("shift", array)? {
        [only] => (None, index(only)?),
        [first, last] => (Some(index(first)?), index(last)?),
        _ => return Err(FormatError::Invalid("shift")),
    };
    if first.is_some_and(|first| first >= counted) {
        return Err(FormatError::Invalid("shift"));
    }
    let lists = fields
        .read("lists", array)?
        .iter()
        .map(|value| match string(value, "lists")? {
            "against" => Ok(ResultList::Against),
            "open_objections" => Ok(ResultList::OpenObjections),
            "facts_not_shown" => Ok(ResultList::FactsNotShown),
            _ => Err(FormatError::NotYet("lists")),
        })
        .collect::<Parsed<_>>()?;
    Ok(ResultRule {
        count,
        first,
        counted,
        lists,
    })
}

fn check_links(steps: &[Step]) -> Parsed<()> {
    let any_rule = |test: &dyn Fn(&Say) -> bool| steps.iter().any(|step| step.say.iter().any(test));
    let is_made = |kind: &str| any_rule(&|say| say.kind == kind);
    // A kind that a vote is about and no step makes comes from `open`.
    let from_open = |kind: &str| !is_made(kind) && any_rule(&|say| say.form.on() == Some(kind));
    let is_known = |kind: &str| is_made(kind) || from_open(kind);
    for (i, step) in steps.iter().enumerate() {
        if let Some(again) = &step.again
            && !steps[..=i].iter().any(|step| &step.name == again)
        {
            return Err(FormatError::Invalid("again.to"));
        }
        if let Some(show) = &step.show
            && !show.iter().all(|kind| is_known(kind))
        {
            return Err(FormatError::Invalid("show"));
        }
        if let Some(deal) = &step.deal
            && !from_open(deal)
        {
            return Err(FormatError::Invalid("deal"));
        }
        for say in &step.say {
            if let Form::Text { to: Some(to), .. } = &say.form
                && !is_known(to)
            {
                return Err(FormatError::Invalid("to"));
            }
            if let Some(because) = &say.because
                && !is_made(&because.kind)
            {
                return Err(FormatError::Invalid("because"));
            }
        }
    }
    Ok(())
}

fn table<'a>(value: &'a Value, key: &'static str) -> Parsed<&'a Table> {
    value.as_table().ok_or(FormatError::Invalid(key))
}

fn array<'a>(value: &'a Value, key: &'static str) -> Parsed<&'a [Value]> {
    value
        .as_array()
        .map(Vec::as_slice)
        .ok_or(FormatError::Invalid(key))
}

fn string<'a>(value: &'a Value, key: &'static str) -> Parsed<&'a str> {
    value.as_str().ok_or(FormatError::Invalid(key))
}

fn boolean(value: &Value, key: &'static str) -> Parsed<bool> {
    value.as_bool().ok_or(FormatError::Invalid(key))
}

fn nonblank(value: &Value, key: &'static str) -> Parsed<String> {
    let text = string(value, key)?;
    if text.trim().is_empty() {
        return Err(FormatError::Invalid(key));
    }
    Ok(text.into())
}

fn name(value: &Value, key: &'static str) -> Parsed<String> {
    let name = string(value, key)?;
    check_name(name, key)?;
    Ok(name.into())
}

fn check_name(name: &str, key: &'static str) -> Parsed<()> {
    let mut bytes = name.bytes();
    if bytes.next().is_some_and(|c| c.is_ascii_lowercase())
        && bytes.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_')
    {
        Ok(())
    } else {
        Err(FormatError::Invalid(key))
    }
}

fn number<T: TryFrom<i64>>(value: &Value, key: &'static str) -> Parsed<T> {
    value
        .as_integer()
        .and_then(|n| T::try_from(n).ok())
        .ok_or(FormatError::Invalid(key))
}

fn positive(value: &Value, key: &'static str) -> Parsed<u16> {
    let num = number(value, key)?;
    if num > 0 {
        Ok(num)
    } else {
        Err(FormatError::Invalid(key))
    }
}

fn range<T: TryFrom<i64> + Ord>(value: &Value, key: &'static str) -> Parsed<(T, T)> {
    let [low, high] = array(value, key)? else {
        return Err(FormatError::Invalid(key));
    };
    let (low, high) = (number(low, key)?, number(high, key)?);
    if low <= high {
        Ok((low, high))
    } else {
        Err(FormatError::Invalid(key))
    }
}

fn duration(value: &Value, key: &'static str) -> Parsed<Duration> {
    let text = string(value, key)?;
    let (n, factor) = if let Some(n) = text.strip_suffix('h') {
        (n, 3600)
    } else if let Some(n) = text.strip_suffix('m') {
        (n, 60)
    } else if let Some(n) = text.strip_suffix('s') {
        (n, 1)
    } else {
        return Err(FormatError::Invalid(key));
    };
    n.parse::<u64>()
        .ok()
        .and_then(|n| n.checked_mul(factor))
        .filter(|n| *n > 0)
        .map(Duration::from_secs)
        .ok_or(FormatError::Invalid(key))
}
