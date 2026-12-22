package demo

type Router interface {
	Handle(path string, handler any)
}

type Store struct{}

func (s *Store) Create() {}

func Register(router Router) {
	router.Handle("/widgets", createWidget)
}

func createWidget(store *Store) {
	store.Create()
}
