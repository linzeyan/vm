package main

import (
	"fmt"
	"net/http"
	"reflect"
	"strings"
	"testing"
)

func TestEveryKindOfObjectIsCounted(t *testing.T) {
	discovery := map[string]string{
		"/api": `{"items":[{"metadata":{"name":""},"versions":[{"version":"v1","resources":[
			{"resource":"bindings","responseKind":{"kind":"Binding"},"scope":"Namespaced","verbs":["create"]},
			{"resource":"nodes","responseKind":{"kind":"Node"},"scope":"Cluster","verbs":["get","list"]},
			{"resource":"configmaps","responseKind":{"kind":"ConfigMap"},"scope":"Namespaced","verbs":["list"]}]}]}]}`,
		"/apis": `{"items":[
			{"metadata":{"name":"events.k8s.io"},"versions":[{"version":"v1","resources":[{"resource":"events","responseKind":{"kind":"Event"},"verbs":["list"]}]}]},
			{"metadata":{"name":"shop.example"},"versions":[
				{"version":"v2","resources":[{"resource":"carts","responseKind":{"kind":"Cart"},"scope":"Namespaced","verbs":["list"]}]},
				{"version":"v1","resources":[{"resource":"carts","responseKind":{"kind":"Cart"},"scope":"Namespaced","verbs":["list"]}]}]}]}`,
	}
	counts := map[string]string{
		"/api/v1/nodes": `{"metadata":{},"items":[{}]}`, "/api/v1/configmaps": `{"metadata":{"remainingItemCount":9},"items":[{}]}`,
	}
	k := fakeKube(t, func(w http.ResponseWriter, r *http.Request) {
		answer, form := discovery[r.URL.Path], "as=APIGroupDiscoveryList"
		if answer == "" {
			answer, form = counts[r.URL.Path], "as=PartialObjectMetadataList"
		}
		if !strings.Contains(r.Header.Get("Accept"), form) {
			t.Errorf("%s was asked for as %s", r.URL, r.Header.Get("Accept"))
		}
		if answer == "" {
			w.WriteHeader(http.StatusServiceUnavailable)
		}
		fmt.Fprint(w, answer)
	})
	all, err := k.kinds()
	if err == nil {
		err = k.count(all)
	}
	if err != nil {
		t.Fatal(err)
	}
	want := []kind{
		{Name: "configmaps", Kind: "ConfigMap", Namespaced: true, Count: 10, path: "/api/v1/configmaps"},
		{Name: "nodes", Kind: "Node", Count: 1, path: "/api/v1/nodes"},
		{Name: "carts.shop.example", Kind: "Cart", Group: "shop.example", Namespaced: true, path: "/apis/shop.example/v2/carts"},
	}
	if !reflect.DeepEqual(all, want) {
		t.Errorf("got  %+v\nwant %+v", all, want)
	}
}

func TestObjectsHaveTheColumnsOfKubectl(t *testing.T) {
	k := fakeKube(t, func(w http.ResponseWriter, r *http.Request) {
		if r.URL.Path != "/api/v1/nodes" || !strings.Contains(r.Header.Get("Accept"), "as=Table") {
			t.Errorf("asked for %s as %s", r.URL, r.Header.Get("Accept"))
		}
		fmt.Fprint(w, `{"columnDefinitions":[{"name":"Name","priority":0},{"name":"Data","priority":0},{"name":"Full","priority":0},
			{"name":"Age","priority":0},{"name":"Internal-IP","priority":1}],"rows":[
			{"cells":["b",1200000,true,"5m","10.0.0.1"],"object":{"metadata":{"name":"b","namespace":"kube-system","creationTimestamp":"1970-01-01T00:00:07Z"}}},
			{"cells":["a","one \"two\"",null,"5m","10.0.0.2"],"object":{"metadata":{"name":"a","namespace":"default","creationTimestamp":"1970-01-01T00:00:08Z"}}}]}`)
	})
	got, err := k.objects(kind{path: "/api/v1/nodes"})
	if err != nil {
		t.Fatal(err)
	}
	want := objects{Columns: []string{"Data", "Full"}, Objects: []object{
		{Namespace: "default", Name: "a", Created: 8, Cells: []string{`one "two"`, ""}},
		{Namespace: "kube-system", Name: "b", Created: 7, Cells: []string{"1200000", "true"}},
	}}
	if !reflect.DeepEqual(got, want) {
		t.Errorf("got  %+v\nwant %+v", got, want)
	}
}
