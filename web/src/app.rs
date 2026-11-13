use leptos::prelude::*;
use leptos_router::{
    components::{Redirect, Route, Router, Routes},
    path,
};

use crate::components::Sidebar;
use crate::pages::{
    audit, book_detail, jobs, library, narration, series_detail, speakers, styleguide,
};

#[component]
pub fn App() -> impl IntoView {
    view! {
        <Router>
            <div class="shell">
                <Sidebar />
                <main class="content">
                    <Routes fallback=|| view! { <p>"Not found"</p> }>
                        <Route path=path!("/") view=|| view! { <Redirect path="/library" /> } />
                        <Route path=path!("/library") view=library::Library />
                        <Route path=path!("/books/:id") view=book_detail::BookDetail />
                        <Route path=path!("/series/:id") view=series_detail::SeriesDetail />
                        <Route path=path!("/speakers") view=speakers::Speakers />
                        <Route path=path!("/narration") view=narration::Narration />
                        <Route path=path!("/jobs") view=jobs::Jobs />
                        <Route path=path!("/transcripts/:id") view=audit::Audit />
                        <Route path=path!("/styleguide") view=styleguide::Styleguide />
                    </Routes>
                </main>
            </div>
        </Router>
    }
}
