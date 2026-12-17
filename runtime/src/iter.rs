/// `rust.Iter[T]`, what `Iterable.items` returns: a way to go through the
/// elements. Each `for` starts again from the first, so it is a value like any
/// other.
pub struct Iter<T>(std::rc::Rc<dyn Fn() -> Box<dyn Iterator<Item = T>>>);

impl<T> Iter<T> {
    pub fn new(start: impl Fn() -> Box<dyn Iterator<Item = T>> + 'static) -> Self {
        Iter(std::rc::Rc::new(start))
    }
}

impl<T: Clone + 'static> Iter<T> {
    pub fn of_list(xs: crate::List<T>) -> Self {
        Iter::new(move || Box::new(xs.clone().into_iter()))
    }
}

impl<T> Clone for Iter<T> {
    fn clone(&self) -> Self {
        Iter(self.0.clone())
    }
}

impl<T> crate::Nullable for Iter<T> {}

impl<T> IntoIterator for Iter<T> {
    type Item = T;
    type IntoIter = Box<dyn Iterator<Item = T>>;
    fn into_iter(self) -> Self::IntoIter {
        (self.0)()
    }
}
