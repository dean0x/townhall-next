//! The end of a talk at a terminal.

use super::*;

#[derive(Default)]
enum Note {
    #[default]
    None,
    Agents,
    Person,
}

impl Note {
    fn mark(&mut self, entry: Visible<'_>, whole: bool) -> Result<String, ViewError> {
        let (rows, author) = entry.person_rows(whole).ok_or(ViewError::Row)?;
        if !rows.is_empty() {
            if author == Author::Person {
                *self = Self::Person;
            } else if matches!(self, Self::None) {
                *self = Self::Agents;
            }
        }
        Ok(rows)
    }

    fn text(self) -> &'static str {
        match self {
            Self::None => "",
            Self::Agents => {
                "Lines with > are written by agents. They can be wrong. The hall does not check them.\n"
            }
            Self::Person => {
                "Lines with > are written by agents or by you. They can be wrong. The hall does not check them.\n"
            }
        }
    }
}

impl View<'_> {
    pub(super) fn person(&self, data: &ResultData) -> Result<String, ViewError> {
        let roster = self.talk.roster().ok_or(ViewError::Row)?;
        if roster.ruling || roster.groups != 1 {
            return self.short(data);
        }
        let mut note = Note::default();
        let quote = |note: &mut Note, label: &str, id| {
            let rows = note.mark(self.entry(id).ok_or(ViewError::Row)?, false)?;
            Ok::<_, ViewError>(format!("{label}:\n{rows}"))
        };
        let mut body = match data.outcome {
            Some(Outcome::Stopped) => {
                self.short_end(Outcome::Stopped, |label, id| quote(&mut note, label, id))?
            }
            Some(Outcome::TooFew) => self.person_few(&data.no_answer)?,
            _ => match self.nothing_found(data.outcome) {
                Some(line) => format!("{line}\n"),
                None => {
                    let last = data.last.as_ref().ok_or(ViewError::Row)?;
                    match self.talk.format().result().count {
                        Count::Points => self.person_points(data, last, &mut note)?,
                        Count::Each => self.short_each(data, last, |line| match line.same {
                            None => {
                                let label = line.shown.to_string();
                                self.person_item(data, line.shown, &label, false, &mut note)
                            }
                            Some(same) => {
                                let entry = self.item_entry(data, line.shown)?;
                                let authors = author_line(&same.authors);
                                let rows = note.mark(entry, false)?;
                                Ok(format!("{}{authors}:\n{rows}", line.letters))
                            }
                        })?,
                        Count::Median => {
                            self.short_numbers(data, last, |label, id| quote(&mut note, label, id))?
                        }
                    }
                }
            },
        };
        body.push_str(&person_missed(&data.no_answer));
        writeln!(body, "Details: hall result {} --details", data.talk)?;
        body.insert_str(0, note.text());
        Ok(body)
    }

    fn person_few(&self, no_answer: &[NoAnswer]) -> Result<String, ViewError> {
        let lap = self.talk.lap(self.track).ok_or(ViewError::Row)?;
        let def = step(self.talk, lap.place.step).ok_or(ViewError::Row)?;
        let close = self.talk.closed(lap).ok_or(ViewError::Row)?;
        if def.close.given && !close.enough {
            let item = self.talk.format().item().ok_or(ViewError::Row)?;
            return Ok(format!("No answer. The agents gave too few {item}s.\n"));
        }
        let plan = self.talk.start(lap).ok_or(ViewError::Row)?;
        let asked = u16::try_from(plan.eligible.len()).map_err(|_| ViewError::Row)?;
        let need = def.close.need.required(asked);
        // Such a step ends a talk only if no agent answered.
        if need == 0 {
            let title = def.title();
            return Ok(format!(
                "No answer. None of the {asked} agents answered in {title}.\n"
            ));
        }
        let (n, verb) = if def.kind == StepKind::Vote {
            (close.counted.len(), "voted")
        } else {
            let place = lap.place;
            let missed = no_answer
                .iter()
                .find(|row| (row.run, row.step, row.lap) == (place.run, place.step, place.lap))
                .map_or(0, |row| row.seats.len());
            let n = usize::from(asked)
                .checked_sub(missed)
                .ok_or(ViewError::Row)?;
            (n, "answered")
        };
        Ok(format!(
            "No answer. Only {n} of {asked} agents {verb}, and {need} are necessary.\n"
        ))
    }

    fn person_item(
        &self,
        data: &ResultData,
        letter: OptionId,
        label: &str,
        whole: bool,
        note: &mut Note,
    ) -> Result<String, ViewError> {
        let line = data
            .options
            .iter()
            .find(|line| line.option == letter)
            .ok_or(ViewError::Row)?;
        let entry = self.entry(line.entry).ok_or(ViewError::Row)?;
        Ok(format!(
            "{label}{}:\n{}",
            line.author_line(),
            note.mark(entry, whole)?
        ))
    }

    fn person_points(
        &self,
        data: &ResultData,
        last: &Tally,
        note: &mut Note,
    ) -> Result<String, ViewError> {
        let format = self.talk.format();
        let item = format.item().ok_or(ViewError::Row)?;
        let Some(Form::Score {
            range: (_, max), ..
        }) = format.counted_rule().map(|rule| &rule.form)
        else {
            return Err(ViewError::Row);
        };
        let points = averages(last).first().ok_or(ViewError::Row)?.1;
        let asked = self.asked_to_vote().ok_or(ViewError::Row)?;
        let voted = last.counted.len();
        let count =
            format!("{points:.1} of {max} points on average. {voted} of {asked} agents voted.");
        let Some(best) = winner(&last.top) else {
            let mut body = format!(
                "No single answer: {} {item}s are equal, with {points:.1} of {max} points each on average. {voted} of {asked} agents voted.\n",
                last.top.len()
            );
            for &letter in last.top.iter().take(FEW) {
                body.push_str(&self.person_item(
                    data,
                    letter,
                    &format!("{} {letter}", capital(item)),
                    false,
                    note,
                )?);
            }
            return Ok(body);
        };
        let mut body = self.person_item(data, best, "Answer", true, note)?;
        writeln!(body, "{count}")?;
        let votes = self.counted_votes(last)?;
        let supporters: Vec<_> = agreeing(votes.values().copied(), best).collect();
        body.push_str(&self.person_why(&supporters, note)?);
        if format.kinds(Use::Against).next().is_some() {
            body.push_str(&self.person_objection(data, best, *max, &votes, note)?);
        }
        body.push_str(&self.person_others(data, item, last, supporters.len(), note)?);
        Ok(body)
    }

    fn person_why(&self, supporters: &[Visible<'_>], note: &mut Note) -> Result<String, ViewError> {
        let n = supporters.len();
        // The second choice of each agent can have the best average.
        if n == 0 {
            return Ok("No agent gives it the most points. It has the best average.\n".into());
        }
        let cites = supporters
            .iter()
            .filter_map(|vote| vote.score())
            .flat_map(|(_, ids)| ids);
        let ids = cites.copied().filter(|&id| self.entry(id).is_some());
        if let Some((id, named)) = count::most_named(ids) {
            let fact = self.entry(id).ok_or(ViewError::Row)?;
            let who = by_count(n, "agent that voted for it", "agents that voted for it");
            let authors = author_line(&self.authors_of(id));
            return Ok(format!(
                "Why, named by {named} of the {n} {who}:{authors}\n{}",
                note.mark(fact, false)?
            ));
        }
        if let Some(vote) = supporters
            .iter()
            .copied()
            .filter(|vote| vote.has_text())
            .min_by_key(|vote| vote.id())
        {
            let who = if n == 1 {
                "the agent that voted for it".into()
            } else {
                format!("one of the {n} agents that voted for it")
            };
            return Ok(format!("Why, from {who}:\n{}", note.mark(vote, false)?));
        }
        Ok("The agents that voted for it give no reason.\n".into())
    }

    fn person_objection(
        &self,
        data: &ResultData,
        best: OptionId,
        max: i16,
        votes: &BTreeMap<SeatId, Visible<'_>>,
        note: &mut Note,
    ) -> Result<String, ViewError> {
        let target = data
            .options
            .iter()
            .find(|line| line.option == best)
            .ok_or(ViewError::Row)?
            .entry;
        let laps = self
            .talk
            .tracks
            .get(&self.track)
            .ok_or(ViewError::Row)?
            .laps
            .values();
        let objections = laps
            .filter_map(|lap| self.talk.closed(lap))
            .flat_map(|close| close.counted.iter());
        let best_objection = objections
            .filter_map(|&id| self.entry(id))
            .filter(|entry| {
                entry.target() == Some(target)
                    && self.talk.format().use_of(entry.kind()) == Some(Use::Against)
            })
            .map(|entry| {
                let score = entry
                    .seat()
                    .and_then(|seat| votes.get(&seat)?.score()?.0.get(&best))
                    .copied();
                (entry, score)
            })
            .min_by_key(|(entry, score)| (score.is_none(), *score, entry.id()));
        let Some((entry, score)) = best_objection else {
            return Ok("No agent wrote an objection to it.\n".into());
        };
        let who = match score {
            Some(points) => format!("gives it {points} of {max} points"),
            None => "did not vote".into(),
        };
        Ok(format!(
            "An objection, from an agent that {who}:\n{}",
            note.mark(entry, false)?
        ))
    }

    fn person_others(
        &self,
        data: &ResultData,
        item: &str,
        last: &Tally,
        agree: usize,
        note: &mut Note,
    ) -> Result<String, ViewError> {
        let voted = last.counted.len();
        let Some(against) = &last.against else {
            return Ok(format!("No agent prefers another {item}.\n"));
        };
        let n = voted.checked_sub(agree).ok_or(ViewError::Row)?;
        let agents = counted(voted, "agent");
        let prefer = by_count(n, "prefers", "prefer");
        let choice = if n > against.ballots.len() {
            format!("other {item}s, for example this")
        } else {
            format!("another {item}")
        };
        self.person_item(
            data,
            against.option,
            &format!("{n} of {agents} {prefer} {choice}"),
            false,
            note,
        )
    }
}

/// A later round asks only some agents, so the count of voters does not show who gave no answer.
fn person_missed(no_answer: &[NoAnswer]) -> String {
    let rounds = no_answer.iter().filter(|row| row.lap > 1);
    rounds
        .map(|row| {
            let agents: Vec<_> = row.seats.iter().map(|seat| seat.get()).collect();
            let noun = by_count(agents.len(), "Agent", "Agents");
            format!("{noun} {} gave no answer in {}.\n", few(&agents), row.name)
        })
        .collect()
}
