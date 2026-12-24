import datetime

from django.test import TestCase, tag
from django.urls import reverse
from django.utils import timezone

from .models import Question


def create_question(text, days):
    """A question that was published so many days from now."""
    time = timezone.now() + datetime.timedelta(days=days)
    return Question.objects.create(text=text, published=time)


class QuestionModelTests(TestCase):
    """The methods of a question."""

    def test_a_future_question_is_not_recent(self):
        question = Question(published=timezone.now() + datetime.timedelta(days=30))
        self.assertIs(question.is_recent(), False)


class QuestionIndexViewTests(TestCase):
    """The page that lists the questions."""

    @classmethod
    def setUpTestData(cls):
        cls.url = reverse("polls:index")

    def test_no_questions(self):
        response = self.client.get(self.url)
        self.assertEqual(response.status_code, 200)
        self.assertContains(response, "No polls are available.")

    @tag("slow")
    def test_two_past_questions(self):
        newer = create_question("Newer?", days=-5)
        older = create_question("Older?", days=-30)
        with self.assertNumQueries(1):
            response = self.client.get(self.url)
        self.assertQuerySetEqual(response.context["questions"], [newer, older])
