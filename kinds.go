package main

import (
	"bytes"
	"cmp"
	"encoding/json/jsontext"
	"encoding/json/v2"
	"errors"
	"net/http"
	"net/url"
	"os"
	"slices"
	"strings"
	"sync"
	"time"
)

// kind is what "vm --json kubernetes NAME kinds" prints of each kind of object that Kubernetes has a list of.
type kind struct {
	Name       string `json:"name"` // as kubectl takes it, for example deployments.apps
	Kind       string `json:"kind"`
	Group      string `json:"group"`
	Namespaced bool   `json:"namespaced"`
	Count      int    `json:"count"`

	path string
}

// objects is what "vm --json kubernetes NAME list KIND" prints: the columns of "kubectl get", without the name and the age.
type objects struct {
	Columns []string `json:"columns"`
	Objects []object `json:"objects"`
}

type object struct {
	Namespace string   `json:"namespace"`
	Name      string   `json:"name"`
	Created   int64    `json:"created"`
	Cells     []string `json:"cells"`
}

// getAs asks for an answer in another form, as https://kubernetes.io/docs/reference/using-api/api-concepts describes them.
func (k *kubeAPI) getAs(form, path string, query url.Values, answer any) error {
	request, err := http.NewRequest(http.MethodGet, "https://"+kubeServer+path+"?"+query.Encode(), nil)
	if err != nil {
		return err
	}
	request.Header.Set("Accept", "application/json;"+form)
	r, err := k.Do(request)
	if err != nil {
		return err
	}
	defer r.Body.Close()
	if r.StatusCode != http.StatusOK {
		return problemf("refused", "%s", r.Status)
	}
	return json.UnmarshalRead(r.Body, answer)
}

// kinds tells all kinds, also those that a user added, with how many there are.
func (k *kubeAPI) kinds() ([]kind, error) {
	var all []kind
	for _, root := range []string{"/api", "/apis"} {
		var answer struct {
			Items []struct {
				Metadata kubeMeta `json:"metadata"`
				Versions []struct {
					Version   string `json:"version"`
					Resources []struct {
						Resource     string `json:"resource"`
						ResponseKind struct {
							Kind string `json:"kind"`
						} `json:"responseKind"`
						Scope string   `json:"scope"`
						Verbs []string `json:"verbs"`
					} `json:"resources"`
				} `json:"versions"`
			} `json:"items"`
		}
		if err := k.getAs("g=apidiscovery.k8s.io;v=v2;as=APIGroupDiscoveryList", root, nil, &answer); err != nil {
			return nil, err
		}
		for _, group := range answer.Items {
			its := group.Metadata.Name
			if len(group.Versions) == 0 || its == "events.k8s.io" { // Those are the events of the first group again.
				continue
			}
			version := group.Versions[0]
			for _, r := range version.Resources {
				if !slices.Contains(r.Verbs, "list") {
					continue
				}
				name, path := r.Resource, root+"/"+version.Version+"/"+r.Resource
				if its != "" {
					name, path = name+"."+its, root+"/"+its+"/"+version.Version+"/"+r.Resource
				}
				all = append(all, kind{Name: name, Kind: r.ResponseKind.Kind, Group: its, Namespaced: r.Scope == "Namespaced", path: path})
			}
		}
	}
	slices.SortFunc(all, func(a, b kind) int { return cmp.Or(cmp.Compare(a.Group, b.Group), cmp.Compare(a.Kind, b.Kind)) })
	return all, nil
}

// count asks for one of each, and for how many more there are. Those that do not tell stay at 0.
func (k *kubeAPI) count(all []kind) error {
	problems := make([]error, len(all))
	var each sync.WaitGroup
	few := make(chan struct{}, 4)
	for i := range all {
		few <- struct{}{}
		each.Go(func() {
			defer func() { <-few }()
			var answer struct {
				Metadata struct {
					RemainingItemCount int `json:"remainingItemCount"`
				} `json:"metadata"`
				Items []struct{} `json:"items"`
			}
			err := k.getAs("g=meta.k8s.io;v=v1;as=PartialObjectMetadataList", all[i].path, url.Values{"limit": {"1"}}, &answer)
			all[i].Count = len(answer.Items) + answer.Metadata.RemainingItemCount
			if _, refused := errors.AsType[problem](err); !refused {
				problems[i] = err
			}
		})
	}
	each.Wait()
	return errors.Join(problems...)
}

func (k *kubeAPI) objects(of kind) (objects, error) {
	var answer struct {
		ColumnDefinitions []struct {
			Name     string `json:"name"`
			Priority int    `json:"priority"`
		} `json:"columnDefinitions"`
		Rows []struct {
			Cells  []jsontext.Value `json:"cells"`
			Object struct {
				Metadata kubeMeta `json:"metadata"`
			} `json:"object"`
		} `json:"rows"`
	}
	if err := k.getAs("g=meta.k8s.io;v=v1;as=Table", of.path, nil, &answer); err != nil {
		return objects{}, err
	}
	var all objects
	var shown []int
	for i, column := range answer.ColumnDefinitions {
		if column.Priority == 0 && !slices.Contains([]string{"name", "namespace", "age", "created at"}, strings.ToLower(column.Name)) {
			shown = append(shown, i)
			all.Columns = append(all.Columns, column.Name)
		}
	}
	all.Objects = make([]object, len(answer.Rows))
	for i, row := range answer.Rows {
		its := object{Namespace: row.Object.Metadata.Namespace, Name: row.Object.Metadata.Name, Created: row.Object.Metadata.CreationTimestamp.Unix()}
		for _, column := range shown {
			its.Cells = append(its.Cells, cellText(row.Cells[column]))
		}
		all.Objects[i] = its
	}
	slices.SortStableFunc(all.Objects, func(a, b object) int {
		return cmp.Or(cmp.Compare(a.Namespace, b.Namespace), cmp.Compare(a.Name, b.Name))
	})
	return all, nil
}

func cellText(cell jsontext.Value) string {
	var text string
	switch cell.Kind() {
	case 'n':
	case '"':
		json.Unmarshal(cell, &text)
	default:
		text = string(cell)
	}
	return text
}

// repeat prints what look sees on one line, each time it is different, until our input ends. What fails is tried again.
func repeat(every time.Duration, look func() (any, error)) error {
	var last []byte
	for ; ; time.Sleep(every) {
		now, err := look()
		if err != nil {
			continue
		}
		line, err := json.Marshal(now)
		if err != nil {
			return err
		}
		if bytes.Equal(line, last) {
			continue
		}
		if _, err := os.Stdout.Write(append(line, '\n')); err != nil {
			return err
		}
		last = line
	}
}

func (m *Machine) watchKube(every time.Duration, look func(*kubeAPI) (any, error)) error {
	endWithInput()
	client, err := m.loginIfOn()
	if err != nil {
		return err
	}
	defer client.Close()
	gone := make(chan error, 1)
	go func() { gone <- client.Wait() }()
	go func() {
		var api *kubeAPI
		gone <- repeat(every, func() (any, error) {
			if api == nil {
				var err error
				if api, err = newKubeAPI(client); err != nil {
					return nil, err
				}
			}
			now, err := look(api)
			if err != nil {
				api.CloseIdleConnections()
				api = nil
			}
			return now, err
		})
	}()
	return problemf("lost", "lost the connection to %s: %w", m.Name, <-gone)
}

func (m *Machine) watchKinds() error {
	return m.watchKube(10*time.Second, func(k *kubeAPI) (any, error) {
		all, err := k.kinds()
		if err == nil {
			err = k.count(all)
		}
		return all, err
	})
}

func (m *Machine) watchObjects(name string) error {
	var of *kind
	return m.watchKube(3*time.Second, func(k *kubeAPI) (any, error) {
		if of == nil {
			all, err := k.kinds()
			if err != nil {
				return nil, err
			}
			i := slices.IndexFunc(all, func(its kind) bool { return its.Name == name })
			if i < 0 {
				return objects{}, nil
			}
			of = &all[i]
		}
		return k.objects(*of)
	})
}
