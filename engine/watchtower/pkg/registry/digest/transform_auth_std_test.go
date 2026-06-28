package digest_test

import (
	"encoding/base64"
	"encoding/json"
	"testing"

	"github.com/xxllllll/dockerdog/engine/watchtower/pkg/registry/digest"
)

func TestTransformAuthAcceptsDockerURLBase64(t *testing.T) {
	raw, err := json.Marshal(map[string]string{"username": "bob", "password": "ghp_token"})
	if err != nil {
		t.Fatal(err)
	}
	got := digest.TransformAuth(base64.URLEncoding.EncodeToString(raw))
	want := base64.StdEncoding.EncodeToString([]byte("bob:ghp_token"))
	if got != want {
		t.Fatalf("TransformAuth URL base64 = %q, want %q", got, want)
	}
}
