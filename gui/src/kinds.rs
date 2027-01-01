//! All that Kubernetes has, of every kind, as kubectl shows it.

use std::collections::BTreeSet;
use std::sync::Arc;

use egui::{Align, Layout, Ui};

use crate::app::{App, Page, Question, View, over};
use crate::docker::{ago, count, order, table, top, whole};
use crate::host::{Machine, Object, Objects, Type};
use crate::kube::{Part, is_own, item_with, told};
use crate::look::{HEIGHT, Kind, button_with, choice, dim, icon, icon_button};

const YAML: View = View::Files;
const VIEWS: [(View, &str); 2] = [(YAML, "YAML"), (View::Info, "狀況")];

/// What the types are for that a user meets first.
const MEANINGS: [(&str, &str); 40] = [
    ("configmaps", "設定"),
    ("endpoints", "服務後面的位址"),
    ("events", "最近發生的事"),
    ("limitranges", "每個 Pod 的用量限制"),
    ("namespaces", "命名空間"),
    ("nodes", "節點"),
    ("persistentvolumeclaims", "要求的儲存空間"),
    ("persistentvolumes", "儲存空間"),
    ("pods", "一起執行的容器"),
    ("resourcequotas", "命名空間的用量限制"),
    ("secrets", "密碼和金鑰"),
    ("serviceaccounts", "程式用的帳號"),
    ("services", "服務"),
    ("controllerrevisions.apps", "工作負載改過的版本"),
    ("daemonsets.apps", "每個節點執行一份"),
    ("deployments.apps", "可以增減份數的程式"),
    ("replicasets.apps", "Deployment 的一個版本"),
    ("statefulsets.apps", "有固定名稱和資料的程式"),
    ("horizontalpodautoscalers.autoscaling", "自動增減份數"),
    ("cronjobs.batch", "定時執行的工作"),
    ("jobs.batch", "執行一次的工作"),
    ("poddisruptionbudgets.policy", "至少要留幾個 Pod"),
    ("endpointslices.discovery.k8s.io", "服務後面的位址"),
    ("ingressclasses.networking.k8s.io", "Ingress 由誰處理"),
    ("ingresses.networking.k8s.io", "從外面連進來的網址"),
    ("networkpolicies.networking.k8s.io", "誰可以連到誰"),
    ("gatewayclasses.gateway.networking.k8s.io", "Gateway 由誰處理"),
    ("gateways.gateway.networking.k8s.io", "從外面連進來的入口"),
    ("httproutes.gateway.networking.k8s.io", "網址連到哪個服務"),
    ("clusterrolebindings.rbac.authorization.k8s.io", "誰有整個叢集的權限"),
    ("clusterroles.rbac.authorization.k8s.io", "整個叢集的權限"),
    ("rolebindings.rbac.authorization.k8s.io", "誰有命名空間的權限"),
    ("roles.rbac.authorization.k8s.io", "命名空間的權限"),
    ("storageclasses.storage.k8s.io", "儲存空間的種類"),
    ("volumeattachments.storage.k8s.io", "接到節點的儲存空間"),
    ("customresourcedefinitions.apiextensions.k8s.io", "自己加的種類"),
    ("apiservices.apiregistration.k8s.io", "Kubernetes API 的各部分"),
    ("leases.coordination.k8s.io", "各部分還在執行的記號"),
    ("priorityclasses.scheduling.k8s.io", "哪個 Pod 先執行"),
    ("addons.k3s.cattle.io", "k3s 附的東西"),
];

fn about_type(its: &Type) -> String {
    match MEANINGS.iter().find(|(name, _)| *name == its.name) {
        Some((_, meaning)) => format!("{meaning} · {}", its.name),
        None => its.name.clone(),
    }
}

fn icon_of(its: &Type) -> &'static str {
    match its.group.as_str() {
        "apps" | "batch" | "autoscaling" | "policy" => return icon::CONTAINER,
        group if group.ends_with("networking.k8s.io") || group == "discovery.k8s.io" => return icon::NETWORK,
        "storage.k8s.io" => return icon::VOLUME,
        _ => {}
    }
    match its.name.as_str() {
        "pods" | "podtemplates" | "replicationcontrollers" => icon::CONTAINER,
        "services" | "endpoints" => icon::NETWORK,
        "persistentvolumes" | "persistentvolumeclaims" => icon::VOLUME,
        "nodes" => icon::MACHINE,
        "events" => icon::LOG,
        "configmaps" | "secrets" => icon::FILE,
        _ => icon::SETTINGS,
    }
}

/// What kubectl tells about one, without the columns that say nothing.
pub fn about_object(its: &Object, columns: &[String]) -> String {
    let said = columns.iter().zip(&its.cells).filter(|(_, cell)| !matches!(cell.as_str(), "" | "<none>" | "<unset>"));
    let space = (!its.space.is_empty()).then(|| its.space.clone());
    space.into_iter().chain(said.map(|(column, cell)| format!("{column} {cell}"))).collect::<Vec<_>>().join(" · ")
}

/// What is lost with it, apart from itself.
fn what_goes_with(of: &str, its: &str, space: &str) -> &'static str {
    match of {
        "namespaces" if is_own(its) || its == "default" => "Kubernetes 自己要用它，刪掉後會壞掉。",
        "namespaces" => "這個命名空間裡的所有東西會一起刪掉。",
        "customresourcedefinitions.apiextensions.k8s.io" => "用它建立的東西會一起刪掉。",
        "persistentvolumeclaims" | "persistentvolumes" => "裡面的資料可能會一起刪掉。",
        _ if is_own(space) => "Kubernetes 自己要用它，刪掉後有些功能可能會壞掉。",
        _ => "",
    }
}

impl App {
    fn type_of(&self, name: &str) -> Option<Type> {
        let seen = self.types.as_ref()?.1.seen.lock().expect("no thread panics").clone()?;
        seen.iter().find(|its| its.name == name).cloned()
    }

    fn objects(&self) -> Option<Arc<Objects>> {
        self.objects.as_ref()?.1.seen.lock().expect("no thread panics").clone()
    }

    /// Keeps what vm.exe tells about all kinds the same as what the page shows.
    pub fn follow_objects(&mut self, server: &str) {
        let of = match &self.page {
            Page::Objects(of) | Page::Object(of, ..) => Some((server.to_string(), of.clone())),
            _ => None,
        };
        let types = of.is_some() || self.page == Page::Kube(Part::All);
        let stale = self.types.as_ref().is_none_or(|(name, feed)| name != server || over(feed));
        if !types {
            self.types = None;
        } else if stale {
            self.types = Some((server.into(), self.host.watch_types(server)));
        }
        let stale = self.objects.as_ref().is_none_or(|(its, feed)| Some(its) != of.as_ref() || over(feed));
        if stale || of.is_none() {
            self.objects = of.map(|(server, of)| ((server.clone(), of.clone()), self.host.watch_objects(&server, &of)));
        }
        if let Page::Object(of, space, name) = &self.page
            && let Some(objects) = self.objects()
            && !objects.all.iter().any(|its| its.space == *space && its.name == *name)
        {
            self.page = Page::Objects(of.clone());
        }
        let command = match &self.page {
            Page::Object(of, space, name) => {
                let words = if self.view == View::Info { vec!["describe"] } else { vec!["get", "--output", "yaml"] };
                let space = if space.is_empty() { vec![] } else { vec!["--namespace", space.as_str()] };
                let all = [vec!["kubectl"], words, vec![of.as_str(), name.as_str()], space].concat();
                Some(all.into_iter().map(String::from).collect::<Vec<_>>())
            }
            _ => None,
        };
        if self.object.as_ref().map(|(command, _)| command) != command.as_ref() {
            let ask = |command: Vec<String>| {
                let words: Vec<_> = command.iter().map(String::as_str).collect();
                let feed = self.host.answer(server, &words);
                (command, feed)
            };
            self.object = command.map(ask);
        }
    }

    /// Those that there are come first.
    pub fn types(&mut self, ui: &mut Ui) {
        let Some(all) = self.types.as_ref().and_then(|(_, feed)| feed.seen.lock().expect("no thread panics").clone())
        else {
            dim(ui, "正在讀取…");
            return;
        };
        let search = self.search.trim().to_lowercase();
        let has = |text: &str| text.to_lowercase().contains(&search);
        let wanted = |its: &&Type| has(&its.kind) || has(&about_type(its));
        let mut all: Vec<_> = all.iter().filter(wanted).collect();
        if all.is_empty() {
            dim(ui, "沒有符合的種類。");
            return;
        }
        all.sort_by_key(|its| (its.count == 0, its.kind.to_lowercase()));
        table(ui, "types", all.len(), |ui, number| {
            let Some(its) = number.map(|number| all[number]) else { return };
            let value = if its.count == 0 { "沒有".into() } else { format!("{} 個", its.count) };
            let words_of = [its.kind.as_str(), &about_type(its), &value];
            let (opened, _) = item_with(ui, &its.name, Err(icon_of(its)), None, words_of, true, 0.0);
            if opened {
                self.search.clear();
                self.page = Page::Objects(its.name.clone());
            }
        });
    }

    pub fn objects_page(&mut self, ui: &mut Ui, of: &str) {
        let Some((_, server, _)) = self.ready_kube(ui) else { return };
        whole(ui, |ui| {
            let (its, objects) = (self.type_of(of), self.objects());
            let kind = its.as_ref().map_or(of, |its| its.kind.as_str());
            let about = objects.as_ref().map_or(String::new(), |objects| format!("{} 個", objects.all.len()));
            let back = top(ui, "回到所有資源", kind, count(about), |_| {});
            if back {
                self.search.clear();
                self.page = Page::Kube(Part::All);
            }
            self.all_news(ui, &server.name);
            ui.horizontal(|ui| {
                ui.set_min_height(HEIGHT);
                if let Some(its) = &its {
                    dim(ui, about_type(its));
                }
                let spaces: BTreeSet<_> = objects.iter().flat_map(|all| &all.all).map(|its| &its.space).collect();
                let spaced = its.as_ref().is_some_and(|its| its.spaced) && !spaces.is_empty();
                self.find_in(ui, spaced.then_some(spaces));
            });
            let Some(objects) = objects else {
                dim(ui, "正在讀取…");
                return;
            };
            let all = if its.as_ref().is_some_and(|its| its.spaced) {
                self.wanted(&objects.all, |its| (&its.space, &its.name))
            } else {
                self.found(&objects.all, |its| its.name.clone())
            };
            if all.is_empty() {
                dim(ui, if objects.all.is_empty() { format!("還沒有 {kind}。") } else { "沒有符合的。".into() });
                return;
            }
            let icon = its.as_ref().map_or(icon::FILE, icon_of);
            table(ui, of, all.len(), |ui, number| {
                let Some(its) = number.map(|number| all[number]) else { return };
                let created = if its.created == 0 { String::new() } else { ago(its.created) };
                let words_of = [its.name.as_str(), &about_object(its, &objects.columns), &created];
                let id = format!("{of}/{}/{}", its.space, its.name);
                let (opened, mut right) = item_with(ui, &id, Err(icon), None, words_of, true, HEIGHT);
                self.delete_object(&mut right, &server, [of, &its.space, &its.name]);
                if opened {
                    self.view = YAML;
                    self.open(Page::Object(of.into(), its.space.clone(), its.name.clone()));
                }
            });
        });
    }

    fn delete_object(&mut self, ui: &mut Ui, server: &Machine, its: [&str; 3]) {
        let [of, space, name] = its;
        // kubectl only forgets a node, and it is there again at once.
        if of == "nodes" {
            return;
        }
        let job = format!("{}/{}", server.name, its.join("/"));
        ui.add_enabled_ui(!self.jobs.contains_key(&job), |ui| {
            if icon_button(ui, icon::DELETE, &format!("刪除 {name}…")).clicked() {
                let place = if space.is_empty() { String::new() } else { self.where_is(space) };
                let of_space = if space.is_empty() { vec![] } else { vec!["--namespace", space] };
                let command = [vec!["kubectl", "delete", of, name, "--wait=false"], of_space].concat();
                self.question = Some(Question::Sure {
                    heading: format!("要刪除 {name} 嗎？"),
                    text: format!("{place}{}", what_goes_with(of, name, space)),
                    yes: "刪除",
                    job: job.clone(),
                    work: vec![order(name, "正在刪除…", &command)],
                });
            }
        });
    }

    pub fn object_page(&mut self, ui: &mut Ui, of: &str, space: &str, name: &str) {
        let Some((_, server, _)) = self.ready_kube(ui) else { return };
        whole(ui, |ui| {
            let kind = self.type_of(of).map_or_else(|| of.into(), |its| its.kind);
            let place = if space.is_empty() { kind.clone() } else { format!("{kind} · {space}") };
            let back = top(ui, &format!("回到 {kind}"), name, count(place), |ui| {
                self.delete_object(ui, &server, [of, space, name]);
            });
            if back {
                self.page = Page::Objects(of.into());
            }
            self.all_news(ui, &server.name);
            ui.horizontal(|ui| {
                choice(ui, &VIEWS, &mut self.view);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if icon_button(ui, icon::RESTART, "重新整理").clicked() {
                        self.object = None;
                    }
                    let Some((_, feed)) = self.object.as_ref().filter(|(_, feed)| feed.ended()) else { return };
                    if button_with(ui, Kind::Plain, icon::COPY, "複製").clicked() {
                        ui.copy_text(
                            String::from_utf8_lossy(&feed.seen.lock().expect("no thread panics")).into_owned(),
                        );
                    }
                });
            });
            if let Some((_, feed)) = &self.object {
                told(ui, feed, name, self.view == View::Info);
            }
        });
    }
}
