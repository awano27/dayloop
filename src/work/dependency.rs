//! Prerequisites are explicit task IDs. Project them through carries and
//! splits on read, so an old journal never needs to be rewritten.
use super::*;
use crate::model::State;
use std::collections::{BTreeMap, BTreeSet, VecDeque};

pub(super) fn specs() -> Vec<Value> {
    vec![
        spec(
            "work_dependencies",
            "仕事ごとの先行作業、分割可否、引き継ぎ元と未解決の依存を確認する",
            json!({}),
            &[],
            false,
        ),
        spec(
            "work_dependency",
            "先行作業と連続作業の要否を設定。先行作業を外すときは空配列を指定する",
            json!({"task_id":{"type":"string"},"predecessor_ids":{"type":"array","items":{"type":"string"},"uniqueItems":true},
                "continuous":{"type":"boolean"},"expected_revision":{"type":"integer","minimum":0},
                "evidence":{"type":"string"}}),
            &[
                "task_id",
                "predecessor_ids",
                "continuous",
                "expected_revision",
                "evidence",
            ],
            true,
        ),
    ]
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Graph {
    /// Unfinished, active work only. Completed leaves are still shown in the editor.
    pub(crate) predecessors: BTreeMap<String, Vec<String>>,
    pub(crate) errors: BTreeMap<String, String>,
    pub(crate) continuous: BTreeMap<String, bool>,
}

struct TaskTree {
    tasks: BTreeMap<String, (State, String)>,
    children: BTreeMap<String, Vec<String>>,
}

impl TaskTree {
    fn read(store: &Store) -> Result<Self> {
        let mut stmt = store
            .connection()
            .prepare("SELECT id,state,title,carried_from FROM tasks ORDER BY id")?;
        let mut tasks = BTreeMap::new();
        let mut children = BTreeMap::<String, Vec<String>>::new();
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let id: String = row.get(0)?;
            let state = State::parse(&row.get::<_, String>(1)?).context("仕事の状態が不明です")?;
            if let Some(parent) = row.get::<_, Option<String>>(3)? {
                children.entry(parent).or_default().push(id.clone());
            }
            tasks.insert(id, (state, row.get(2)?));
        }
        Ok(Self { tasks, children })
    }

    /// Resolve every branch, including a cancelled or missing last step.
    /// No recursive call stack is required, even for a long chain of carries.
    fn endpoints(&self, root: &str) -> Result<Vec<String>> {
        let mut pending = vec![root.to_owned()];
        let mut seen = BTreeSet::new();
        let mut out = vec![];
        while let Some(id) = pending.pop() {
            ensure!(seen.insert(id.clone()), "持ち越し先が循環しています");
            let children = self.children.get(&id);
            // A partial advance can leave some work on the original task.
            if children.is_none() || self.tasks.get(&id).is_some_and(|(s, _)| !s.is_terminal()) {
                out.push(id.clone());
            }
            if let Some(next) = children {
                pending.extend(next.iter().cloned());
            }
        }
        Ok(out)
    }

    /// A child may explicitly replace inherited prerequisites, even with [].
    fn targets(&self, root: &str, definitions: &BTreeMap<String, Value>) -> Vec<String> {
        let mut pending = vec![root.to_owned()];
        let mut seen = BTreeSet::new();
        let mut out = vec![];
        while let Some(id) = pending.pop() {
            if !seen.insert(id.clone()) || (id != root && definitions.contains_key(&id)) {
                continue;
            }
            if self.tasks.get(&id).is_some_and(|(s, _)| !s.is_terminal()) {
                out.push(id.clone());
            }
            if let Some(next) = self.children.get(&id) {
                pending.extend(next.iter().cloned());
            }
        }
        out
    }
}

impl Graph {
    /// Kahn's algorithm leaves both cycles and the work depending on them
    /// unresolved. Separate components remain usable and can still be edited.
    fn check_chains(&mut self) {
        let mut left = BTreeMap::<String, usize>::new();
        let mut downstream = BTreeMap::<String, Vec<String>>::new();
        for (task, preds) in &self.predecessors {
            left.insert(task.clone(), preds.len());
            for pred in preds {
                left.entry(pred.clone()).or_insert(0);
                downstream
                    .entry(pred.clone())
                    .or_default()
                    .push(task.clone());
            }
        }
        let mut queue: VecDeque<_> = left
            .iter()
            .filter(|(_, n)| **n == 0)
            .map(|(id, _)| id.clone())
            .collect();
        while let Some(id) = queue.pop_front() {
            for child in downstream.get(&id).into_iter().flatten() {
                if self.errors.contains_key(&id) {
                    self.errors
                        .entry(child.clone())
                        .or_insert_with(|| "先行作業に未解決の依存があります".into());
                }
                if let Some(count) = left.get_mut(child) {
                    *count -= 1;
                    if *count == 0 {
                        queue.push_back(child.clone());
                    }
                }
            }
        }
        for (id, count) in left {
            if count > 0 {
                self.errors.insert(
                    id,
                    "先行作業の依存が循環しています。前提を見直してください".into(),
                );
            }
        }
    }
}

fn project(store: &Store, with_items: bool) -> Result<(Graph, Vec<Value>)> {
    let mut graph = Graph::default();
    let mut items = vec![];
    let definitions = records(store, "dependency")?
        .into_iter()
        .map(|d| Ok((text(&d, "id")?.to_owned(), d)))
        .collect::<Result<BTreeMap<_, _>>>()?;
    if definitions.is_empty() {
        return Ok((graph, items));
    }
    let tree = TaskTree::read(store)?;
    let mut cache = BTreeMap::<String, Vec<String>>::new();
    for (root, def) in &definitions {
        let targets = tree.targets(root, &definitions);
        if targets.is_empty() {
            continue;
        }
        let mut endpoints = BTreeSet::new();
        let mut problem = None;
        for raw in def["predecessor_ids"]
            .as_array()
            .context("先行作業の一覧が不正です")?
        {
            let key = raw.as_str().context("先行作業のIDが不正です")?;
            if !cache.contains_key(key) {
                match tree.endpoints(key) {
                    Ok(ids) => {
                        cache.insert(key.to_owned(), ids);
                    }
                    Err(err) => {
                        problem = Some(err.to_string());
                        endpoints.insert(key.to_owned());
                        continue;
                    }
                }
            }
            endpoints.extend(cache[key].iter().cloned());
        }
        let mut waiting = vec![];
        let mut titles = BTreeMap::new();
        for id in &endpoints {
            if let Some((state, title)) = tree.tasks.get(id) {
                if with_items {
                    titles.insert(id, title);
                }
                if !state.is_terminal() {
                    waiting.push(id.clone());
                } else if *state != State::Done {
                    problem = Some(format!(
                        "先行作業「{title}」が完了せずに終わっています。前提を確認してください"
                    ));
                }
            } else {
                problem = Some("先行作業が見つかりません。前提を確認してください".to_owned());
            }
        }
        for id in targets {
            if let Some(message) = &problem {
                graph.errors.insert(id.clone(), message.clone());
            }
            if !waiting.is_empty() {
                graph.predecessors.insert(id.clone(), waiting.clone());
            }
            if let Some(continuous) = def["continuous"].as_bool() {
                graph.continuous.insert(id.clone(), continuous);
            }
            if with_items {
                let mut row = def.clone();
                if id != *root {
                    row["id"] = json!(id);
                    row["task_id"] = json!(id);
                    row["inherited_from"] = json!(root);
                    row["revision"] = json!(0);
                }
                row["predecessor_ids"] = json!(endpoints);
                row["predecessor_titles"] = json!(titles);
                items.push(row);
            }
        }
    }
    graph.check_chains();
    Ok((graph, items))
}

pub(crate) fn load(store: &Store) -> Result<Graph> {
    Ok(project(store, false)?.0)
}

pub(crate) fn list(store: &Store) -> Result<Value> {
    let (graph, items) = project(store, true)?;
    Ok(json!({"items":items,"predecessors":graph.predecessors,"errors":graph.errors}))
}

pub(crate) fn ensure_ready(store: &Store, id: &str) -> Result<()> {
    let graph = load(store)?;
    if let Some(reason) = graph.errors.get(id) {
        bail!("{reason}");
    }
    if let Some(ids) = graph.predecessors.get(id) {
        bail!(
            "先行作業が{}件残っています。完了を確認してから進めてください",
            ids.len()
        );
    }
    Ok(())
}

pub(super) fn edit(store: &Store, v: &Value) -> Result<Value> {
    let task = exact_task(store, text(v, "task_id")?)?;
    ensure!(!task.state.is_terminal(), "未処理の仕事を指定してください");
    if let Some(date) = &task.plan_date {
        ensure!(
            store.get_day(date)?.is_none_or(|d| d.closed_at.is_none()),
            "終了した日の仕事は変更できません"
        );
    }
    let evidence = text(v, "evidence")?;
    let revision = integer(v, "expected_revision", 0, i64::MAX - 1)?;
    let mut ids = BTreeSet::new();
    for raw in v["predecessor_ids"]
        .as_array()
        .context("先行作業を一覧で指定してください")?
    {
        let id = raw.as_str().context("先行作業を完全IDで指定してください")?;
        ensure!(
            !id.trim().is_empty() && id != task.id,
            "自分自身を先行作業にはできません"
        );
        ensure!(ids.insert(id), "同じ先行作業を複数回指定できません");
        exact_task(store, id)?;
    }
    let continuous = v["continuous"]
        .as_bool()
        .context("連続作業の要否を指定してください")?;
    let row = json!({"id":task.id,"task_id":task.id,"predecessor_ids":ids,"continuous":continuous,
        "revision":revision,"evidence":evidence});
    let stored = save(
        store,
        "dependency",
        "set",
        row,
        Some("作業の前提と時間の使い方を確認"),
        Some(evidence),
    )?;
    // Validate the materialized lineage inside the same writer transaction.
    // A rejected edit rolls back its history and retry receipt as well.
    let graph = load(store)?;
    if let Some(message) = graph.errors.get(&task.id) {
        bail!("{message}");
    }
    pause_running(store, &graph)?;
    Ok(json!({"dependency":stored}))
}

fn pause_running(store: &Store, graph: &Graph) -> Result<()> {
    if let Some(active) = timing::running_id(store.connection())? {
        if graph
            .predecessors
            .get(&active)
            .is_some_and(|ids| !ids.is_empty())
            || graph.errors.contains_key(&active)
        {
            timing::stop(store.connection(), &active, "dependency")?;
        }
    }
    Ok(())
}
/// Stop the clock of a task whose predecessor is unfinished again.
pub(crate) fn pause_blocked(store: &Store) -> Result<()> {
    pause_running(store, &load(store)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deep_dependencies_and_cycles_do_not_recurse() {
        let mut graph = Graph::default();
        for i in 1..10_000 {
            graph
                .predecessors
                .insert(i.to_string(), vec![(i - 1).to_string()]);
        }
        graph.check_chains();
        assert!(graph.errors.is_empty());
        graph.predecessors.insert("0".into(), vec!["9999".into()]);
        graph.check_chains();
        assert_eq!(graph.errors.len(), 10_000);
    }
}
